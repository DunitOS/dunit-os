//! Compile-only native MT7921/MT7961 PCIe firmware adapter.
//! No caller or boot enable switch. Requires a genuinely verified BAR0
//! resource and an exclusive quiesced endpoint from the platform owner.
//! Do not size a live BAR or call from the read-only inventory path.

use crate::{
    clock::{monotonic_ns, Deadline},
    drivers::{dma::DmaRegion, pci::{self, PciBar, PciBarInfo, PciDevice}},
    memory::vmm,
};
use core::{
    ptr::{copy_nonoverlapping, read_volatile, write_volatile},
    sync::atomic::{fence, AtomicBool, Ordering},
};
use super::{boot, capability, runtime_rx, rx::{self, BootIo, Posted}, tx::{self, Frame, Queue, RingLayout, TxIo}};

use super::native_layout::{BAR_BYTES, DMA_LIMIT, WFDMA, TX_PORTS, RX_PORTS, bar_extent, tx_regs, rx_regs, span_fits, entry_offset};
const PCI_MASTER:u16=1<<2;
const PCI_MEM:u16=1<<1;
const PCI_IO:u16=1;
const PCI_INTX_OFF:u16=1<<10;
const GLO:usize=WFDMA+0x208;
const GLO_ENABLE:u32=1|4;
const GLO_BUSY:u32=2|8;
const DMA_RESET:usize=WFDMA+0x100;
const RESET_BITS:u32=(1<<4)|(1<<5);
const HOST_INT_ENA:usize=WFDMA+0x204;
const MCU_SW_INT_ENA:usize=WFDMA+0x1f4;
const PCIE_MAC_INT_ENA:usize=0x10188;
const PCIE_MAC_PM:usize=0x10194;
const REMAP_L1:usize=0xfe24c;
const REMAP_WINDOW:usize=0x40000;
const CONN_LPCTL:usize=0xe0010; // 0x7c060010 in fixed map
const CONN_MISC:usize=0xe00f0; // 0x7c0600f0 in fixed map
const WFSYS_RESET:u32=0x18000140;
const CHIP_ID:u32=0x70010200;
const HW_REV:u32=0x70010204;
const HW_BOUND:u32=0x70010020;
const TOP_LPCR:u32=0x18060010;
const MAX_SPINS:usize=32_000_000;

static CLAIMED:AtomicBool=AtomicBool::new(false);
#[derive(Debug)]
pub(crate) enum Error {
    Endpoint, Config, Aperture, Busy, Mapping, Memory, Identity, Register,
    Reset, Queue, State, FirmwarePin, Build(boot::BuildError),
}

/// Private trust boundary: the platform still has to supply a resource
/// extent and prior controller stop proof. Dunit does not yet expose such an
/// MT7921 BAR0 resource witness. No ordinary caller may manufacture one from
/// the assigned address alone.
struct VerifiedBar0 { device:PciDevice, bar:PciBarInfo, status:u8, chip:super::Chip }

impl VerifiedBar0 {
    /// # Safety
    /// The caller exclusively owns this function and has already physically
    /// verified the BAR0 resource extent, quiescent controller, stopped DMA,
    /// absence of outstanding transactions, and the direct coherent DMA
    /// address domain (physical addresses used by DmaRegion are device-visible). This may not be satisfied by
    /// a merely decoded base or by sizing an active BAR. No other owner may
    /// access the function until retirement.
    unsafe fn from_quiesced_resource(device:PciDevice,bar:PciBarInfo)->Result<Self,Error>{
        let chip=super::Chip::from_pci(device.vendor_id,device.device_id).ok_or(Error::Endpoint)?;
        if (device.class_code,device.subclass,device.header_type&0x7f)!=(2,0x80,0)
            || cfg_read(device,0)!=(u32::from(device.vendor_id)|(u32::from(device.device_id)<<16))
            || !pci::message_interrupts_disabled(device) {
            return Err(Error::Endpoint);
        }
        let status=pcie_d0_status(device).ok_or(Error::Endpoint)?;
        if pci::read_assigned_memory_bar(device,0)!=Some(bar.bar)
            || bar.size<BAR_BYTES as u64 || !bar.size.is_power_of_two() {
            return Err(Error::Aperture);
        }
        let base=bar_base(bar.bar)?;
        if !bar_extent(base as u64,bar.size) {
            return Err(Error::Aperture);
        }
        let command=pci::command(device);
        let value=cfg_read(device,status);
        if command==u16::MAX || command&PCI_MASTER!=0 || value==u32::MAX || value&(1<<21)!=0 {
            return Err(Error::Busy);
        }
        Ok(Self{device,bar,status,chip})
    }
}

fn bar_base(bar:PciBar)->Result<usize,Error>{
    match bar {PciBar::Memory32(x)=>Ok(x as usize),PciBar::Memory64(x)=>usize::try_from(x).map_err(|_|Error::Aperture),_=>Err(Error::Aperture)}
}
fn cfg_read(device:PciDevice,off:u8)->u32{pci::read_config(device.bus,device.device,device.function,off)}
fn pcie_d0_status(device:PciDevice)->Option<u8>{
    let mut next=device.capabilities.first_pointer;let mut seen=0u64;let mut status=None;let mut d0=false;
    for _ in 0..48{
        if next==0 {return if d0 {status}else{None};}
        if next<0x40 || next&3!=0 || seen&(1u64<<(next/4))!=0 {return None;}
        seen|=1u64<<(next/4);
        let cap=cfg_read(device,next);if cap==u32::MAX{return None;}
        if cap as u8==1 {
            if d0||next>0xf8{return None;}
            let pm=cfg_read(device,next+4);
            if pm==u32::MAX || pm&3!=0{return None;}
            d0=true;
        }else if cap as u8==0x10{
            if status.is_some()||next>0xf4 || !matches!((cap>>20)&15,0|1|9){return None;}
            status=Some(next+8);
        }
        next=(cap>>8) as u8;
    }
    None
}

struct Registers { base:usize }
impl Registers{
    fn new(physical:usize)->Result<Self,Error>{
        let base=vmm::map_mmio_region(physical,BAR_BYTES).ok_or(Error::Mapping)?;
        Ok(Self{base})
    }
    fn ptr(&self,off:usize)->Result<*mut u32,Error>{
        if off&3!=0 || off>BAR_BYTES-4{return Err(Error::Register);}
        Ok((self.base+off) as *mut u32)
    }
    fn read(&self,off:usize)->Result<u32,Error>{
        let val=u32::from_le(unsafe{read_volatile(self.ptr(off)? as *const u32)});
        if val==u32::MAX {Err(Error::Register)}else{Ok(val)}
    }
    fn write(&self,off:usize,val:u32)->Result<(),Error>{
        unsafe{write_volatile(self.ptr(off)?,val.to_le())};Ok(())
    }
    fn exact(&self,off:usize,val:u32)->Result<(),Error>{
        self.write(off,val)?;if self.read(off)?!=val {Err(Error::Register)}else{Ok(())}
    }
    fn update(&self,off:usize,clear:u32,set:u32)->Result<(),Error>{
        self.write(off,(self.read(off)?&!clear)|set)
    }
    fn wait(&self,off:usize,mask:u32,want:u32,ms:u64)->Result<(),Error>{
        let until=Deadline::after_ms(ms);
        for _ in 0..MAX_SPINS{
            if self.read(off)?&mask==want{return Ok(());}
            if until.expired(){break;}core::hint::spin_loop();
        }
        Err(Error::Busy)
    }
    fn remap(&self,addr:u32)->Result<usize,Error>{
        // Only these five vendor-fixed direct-remap sites are needed for
        // the private firmware probe. No arbitrary address forwarding API.
        if !matches!(addr,WFSYS_RESET|CHIP_ID|HW_REV|HW_BOUND|TOP_LPCR){return Err(Error::Register);}
        let base=addr>>16;
        self.update(REMAP_L1,0xffff,base)?;
        if self.read(REMAP_L1)?&0xffff!=base{return Err(Error::Register);}
        Ok(REMAP_WINDOW+(addr as usize&0xffff))
    }
    fn l1_read(&self,addr:u32)->Result<u32,Error>{self.read(self.remap(addr)?)}
    fn wfsys_reset(&self)->Result<(),Error>{
        let off=self.remap(WFSYS_RESET)?;
        self.update(off,1,0)?;
        if self.l1_read(WFSYS_RESET)?&1!=0{return Err(Error::Reset);}
        delay_ms(50)?;
        let off=self.remap(WFSYS_RESET)?; // remap may have changed during reset
        self.update(off,0,1)?;
        let until=Deadline::after_ms(500);
        for _ in 0..MAX_SPINS{
            if self.l1_read(WFSYS_RESET)?&(1|16)==(1|16){return Ok(());}
            if until.expired(){break;}core::hint::spin_loop();
        }
        Err(Error::Reset)
    }
    fn disable(&self)->Result<(),Error>{
        self.exact(HOST_INT_ENA,0)?;self.exact(MCU_SW_INT_ENA,0)?;
        self.exact(PCIE_MAC_INT_ENA,0)?;
        self.update(GLO,GLO_ENABLE|(1<<15)|(1<<28)|(1<<27)|(1<<21),0)?;
        self.wait(GLO,GLO_ENABLE|GLO_BUSY,0,100)?;
        self.update(WFDMA+0x2b0,1<<6,0)?; // disable DMASHDL
        self.update(0xd6004,0,1<<28)?; // fixed-map MT_DMASHDL_SW_CONTROL
        let rst=self.read(DMA_RESET)?;
        self.write(DMA_RESET,rst&!RESET_BITS)?;
        self.wait(DMA_RESET,RESET_BITS,0,100)?;
        self.write(DMA_RESET,rst|RESET_BITS)?;
        self.wait(DMA_RESET,RESET_BITS,RESET_BITS,100)?;
        self.wait(GLO,GLO_ENABLE|GLO_BUSY,0,100)
    }
    fn clear_pointers(&self)->Result<(),Error>{
        if self.read(GLO)?&(GLO_BUSY|GLO_ENABLE)!=0{return Err(Error::Busy);}
        for port in TX_PORTS {self.program(tx_regs(port),0,0)?;}
        for port in RX_PORTS {self.program(rx_regs(port),0,0)?;}
        Ok(())
    }
    fn program(&self,base:usize,address:u32,count:u16)->Result<(),Error>{
        self.exact(base,address)?;self.exact(base+4,u32::from(count))?;
        self.exact(base+8,0)?;self.exact(base+12,0)
    }
    fn publish(&self,base:usize,index:u16)->Result<(),Error>{
        fence(Ordering::SeqCst);self.exact(base+8,u32::from(index))
    }
}
impl Drop for Registers{fn drop(&mut self){let _=vmm::unmap_mmio_region(self.base,BAR_BYTES);}}
fn delay_ms(ms:u64)->Result<(),Error>{
    let until=Deadline::after_ms(ms);
    for _ in 0..MAX_SPINS{
        if until.expired(){return Ok(());}core::hint::spin_loop();
    }
    Err(Error::Busy)
}

struct RingMemory {
    desc:DmaRegion,
    data:Option<DmaRegion>,
    count:u16,
    slot:usize,
}
impl RingMemory {
    fn new(count:u16,slot:usize)->Result<Self,Error>{
        if count==0 || count>2048 || !matches!(slot,0|2048|4096){return Err(Error::Queue);}
        let desc_len=usize::from(count)*16;
        let desc=DmaRegion::allocate_below(desc_len,DMA_LIMIT).ok_or(Error::Memory)?;
        if !span_fits(desc.physical(),desc_len){return Err(Error::Memory);}
        let data=if slot==0 {None}else{
            let bytes=usize::from(count)*slot;
            let data=DmaRegion::allocate_below(bytes,DMA_LIMIT).ok_or(Error::Memory)?;
            if !span_fits(data.physical(),bytes){return Err(Error::Memory);}
            Some(data)
        };
        Ok(Self{desc,data,count,slot})
    }
    fn desc_base(&self)->u32{self.desc.physical() as u32}
    fn buf_base(&self)->Result<u32,Error>{self.data.as_ref().map(|d|d.physical() as u32).ok_or(Error::Queue)}
    fn desc_ptr(&self,i:u16)->Result<*mut u32,Error>{
        let off=entry_offset(self.count,i,16,16).ok_or(Error::Queue)?;
        Ok((self.desc.virtual_address()+off) as *mut u32)
    }
    fn slot_address(&self,i:u16)->Result<u32,Error>{
        let off=entry_offset(self.count,i,self.slot,self.slot).ok_or(Error::Queue)?;
        Ok(self.buf_base()?+off as u32)
    }
    fn slot_ptr(&self,i:u16,len:usize)->Result<*mut u8,Error>{
        let off=entry_offset(self.count,i,self.slot,len).ok_or(Error::Queue)?;
        let d=self.data.as_ref().ok_or(Error::Queue)?;
        Ok((d.virtual_address()+off) as *mut u8)
    }
    fn put_desc(&self,i:u16,bytes:&[u8;16])->Result<(),Error>{
        let p=self.desc_ptr(i)?;
        for w in [0usize,2,3,1]{
            let value=u32::from_le_bytes(bytes[w*4..w*4+4].try_into().unwrap());
            unsafe{write_volatile(p.add(w),value.to_le())};
        }
        Ok(())
    }
    fn read_desc(&self,i:u16)->Result<[u8;16],Error>{
        let p=self.desc_ptr(i)?;
        let ctrl=u32::from_le(unsafe{read_volatile(p.add(1))});
        let mut bytes=[0;16];
        bytes[4..8].copy_from_slice(&ctrl.to_le_bytes());
        if ctrl>>31==0{return Ok(bytes);}
        fence(Ordering::SeqCst);
        for w in [0usize,2,3]{
            let word=u32::from_le(unsafe{read_volatile(p.add(w))});
            bytes[w*4..w*4+4].copy_from_slice(&word.to_le_bytes());
        }
        if u32::from_le(unsafe{read_volatile(p.add(1))})!=ctrl{return Err(Error::Queue);}
        Ok(bytes)
    }
    fn tx_reset(&self)->Result<(),Error>{
        let mut done=[0;16];done[4..8].copy_from_slice(&(1u32<<31).to_le_bytes());
        for i in 0..self.count{self.put_desc(i,&done)?;}
        Ok(())
    }
    fn post_rx(&self,i:u16)->Result<(),Error>{
        let mut d=[0;16];d[..4].copy_from_slice(&self.slot_address(i)?.to_le_bytes());
        d[4..8].copy_from_slice(&((self.slot as u32)<<16).to_le_bytes());
        self.put_desc(i,&d)
    }
    fn expose(&mut self){self.desc.publish();if let Some(d)=self.data.as_mut(){d.publish();}}
    /// Only called after owner has proved reset, bus master off and drain.
    unsafe fn retire(&mut self){
        unsafe{self.desc.retire_after_reset()};
        if let Some(d)=self.data.as_mut(){unsafe{d.retire_after_reset()};}
    }
}

struct NativeIo {
    endpoint:VerifiedBar0,
    registers:Option<Registers>,
    command:u16,
    claimed:bool,
    reset_allowed:bool,
    enabled:bool,
    retired:bool,
    initialized:u8,
    fw:RingMemory,
    wm:RingMemory,
    boot_rx:RingMemory,
    data_tx:RingMemory,
    data_rx:RingMemory,
    later_rx:RingMemory,
    later_cursor:runtime_rx::Cursor,
}

impl NativeIo {
    fn allocate(endpoint:VerifiedBar0)->Result<Self,Error>{
        // Match upstream ring counts; post spare slots to both extra RX
        // rings, even though no runtime radio/data path is installed here.
        Ok(Self{endpoint,registers:None,command:0,claimed:false,reset_allowed:false,enabled:false,retired:false,initialized:0,
            fw:RingMemory::new(128,4096)?,wm:RingMemory::new(256,4096)?,
            boot_rx:RingMemory::new(8,rx::RX_BYTES)?,
            data_tx:RingMemory::new(2048,0)?,data_rx:RingMemory::new(1536,rx::RX_BYTES)?,
            later_rx:RingMemory::new(512,rx::RX_BYTES)?,later_cursor:runtime_rx::Cursor::new()})
    }

    /// Build the real native boot coordinator. This only allocates fresh RAM;
    /// actual register access starts in its initialize method. The witness
    /// must come from the separate platform resource/ownership provider.
    fn prepare<'a>(endpoint:VerifiedBar0,patch:&'a[u8],wm:&'a[u8])
        ->Result<boot::Boot<'a,Self>,Error>{
        // A private diagnostic qualifies one reviewed release pair only.
        // Match the exact official images before allocating or mapping.
        let pair=endpoint.chip.pair();
        if patch.len()!=pair.patch.bytes||wm.len()!=pair.wm.bytes
            || crate::entropy::sha256(patch)!=pair.patch.sha256
            || crate::entropy::sha256(wm)!=pair.wm.sha256 {
            return Err(Error::FirmwarePin);
        }
        let io=Self::allocate(endpoint)?;
        let layout=tx::Layout::new(io.fw.desc_base().into(),io.fw.buf_base()?.into(),
                io.wm.desc_base().into(),io.wm.buf_base()?.into()).ok_or(Error::Memory)?;
        let desc=u64::from(io.boot_rx.desc_base());let buf=u64::from(io.boot_rx.buf_base()?);
        boot::Boot::new(patch,wm,layout,desc,buf,io).map_err(Error::Build)
    }

    fn regs(&self)->Result<&Registers,Error>{self.registers.as_ref().ok_or(Error::State)}
    fn config_command(&self,master:bool)->Result<(),Error>{
        if self.command==0{return Err(Error::Config);}
        let cmd=if master {self.command|PCI_MASTER}else{self.command&!PCI_MASTER};
        if !pci::set_command_checked(self.endpoint.device,cmd){return Err(Error::Config);}
        Ok(())
    }
    fn wait_pcie_idle(&self)->Result<(),Error>{
        let deadline=Deadline::after_ms(200);
        for _ in 0..MAX_SPINS{
            let value=cfg_read(self.endpoint.device,self.endpoint.status);
            if value==u32::MAX{return Err(Error::Config);}
            if value&(1<<21)==0{return Ok(());}
            if deadline.expired(){break;}
            core::hint::spin_loop();
        }
        Err(Error::Busy)
    }
    fn claim(&mut self)->Result<(),Error>{
        if self.claimed{return Err(Error::State);}
        let device=self.endpoint.device;
        let old=pci::command(device);
        if old==u16::MAX || old&PCI_MASTER!=0
            || cfg_read(device,0)!=(u32::from(device.vendor_id)|(u32::from(device.device_id)<<16))
            || pci::read_assigned_memory_bar(device,0)!=Some(self.endpoint.bar.bar)
            || pcie_d0_status(device)!=Some(self.endpoint.status)
            || !pci::message_interrupts_disabled(device) {
            return Err(Error::Endpoint);
        }
        if CLAIMED.compare_exchange(false,true,Ordering::AcqRel,Ordering::Acquire).is_err(){
            return Err(Error::Busy);
        }
        self.claimed=true;
        self.wait_pcie_idle()?;
        let physical=bar_base(self.endpoint.bar.bar)?;
        self.registers=Some(Registers::new(physical)?);
        self.command=(old&!(PCI_MASTER|PCI_IO))|PCI_MEM|PCI_INTX_OFF;
        self.config_command(false)?;
        let r=self.regs()?;
        // Reobserve the platform's quiescence assertion before even a
        // remap/ownership register write. Failure keeps mastering disabled;
        // it does not license sizing or resetting an inherited live BAR.
        if r.read(GLO)?&(GLO_BUSY|GLO_ENABLE)!=0{return Err(Error::Busy);}
        // Obtain the vendor-defined ownership transition before touching
        // chip-identification and reset registers.
        r.write(CONN_LPCTL,1)?;r.wait(CONN_LPCTL,1<<2,1<<2,500)?;
        r.write(CONN_LPCTL,2)?;r.wait(CONN_LPCTL,1<<2,0,500)?;
        let chip=r.l1_read(CHIP_ID)?;
        if chip!=self.endpoint.chip.hw_chip()
            || (chip==0x7961 && r.l1_read(HW_BOUND)?&(1<<7)!=0)
            || r.l1_read(HW_REV)?&0xff==0xff {
            return Err(Error::Identity);
        }
        // A failed aperture/quiescence/identity precondition never licenses
        // later vendor reset writes during the generic retire path.
        self.reset_allowed=true;
        let r=self.regs()?;
        // Start from an explicitly stopped/reset WFDMA and fresh WM, not a
        // device allegedly ready because firmware left stale registers.
        r.disable()?;
        r.wfsys_reset()?;
        r.disable()?;
        r.clear_pointers()?;
        let own=r.remap(TOP_LPCR)?;
        r.write(own,2)?;r.wait(own,1,0,500)?;
        r.update(PCIE_MAC_PM,0,1<<8)?;
        if r.read(CONN_MISC)?&3==3{return Err(Error::Reset);}
        Ok(())
    }

    fn tx_ring(&self,q:Queue)->&RingMemory{
        match q {Queue::Firmware=>&self.fw,Queue::Wm=>&self.wm}
    }
    fn tx_ring_mut(&mut self,q:Queue)->&mut RingMemory{
        match q {Queue::Firmware=>&mut self.fw,Queue::Wm=>&mut self.wm}
    }

    fn setup_auxiliary(&mut self)->Result<(),Error>{
        self.data_tx.tx_reset()?;
        self.data_tx.expose();
        self.regs()?.program(tx_regs(0),self.data_tx.desc_base(),self.data_tx.count)?;
        for id in [2,4] {
            let ring=if id==2{&mut self.data_rx}else{&mut self.later_rx};
            for i in 0..ring.count-1{ring.post_rx(i)?;}
            ring.expose();
            let (base,count)=(ring.desc_base(),ring.count);
            self.regs()?.program(rx_regs(id),base,count)?;
            self.regs()?.publish(rx_regs(id),count-1)?;
        }
        Ok(())
    }

    fn stop(&mut self)->Result<(),Error>{
        self.enabled=false;
        if !self.claimed {
            // No BAR mapping, DMA publication or register transaction ever
            // occurred; allocations may be dropped normally.
            self.retired=true;return Ok(());
        }
        if self.retired{return Err(Error::State);}
        if !self.reset_allowed {
            // Only best-effort PCI mastering-off is permitted after a
            // rejected preflight. Keep the claim; no vendor reset or DMA
            // allocation release is authorized by insufficient evidence.
            let _=self.config_command(false);
            return Err(Error::Busy);
        }
        // Never retire any allocation until independent proofs succeed.
        let disabled=self.regs().and_then(Registers::disable);
        let master_off=self.config_command(false);
        disabled?;master_off?;
        self.wait_pcie_idle()?;
        let r=self.regs()?;
        r.wfsys_reset()?;
        r.disable()?;
        r.clear_pointers()?;
        if r.read(CONN_MISC)?&3==3 || r.read(GLO)?&(GLO_BUSY|GLO_ENABLE)!=0 {
            return Err(Error::Reset);
        }
        if pci::command(self.endpoint.device)!=(self.command&!PCI_MASTER){return Err(Error::Config);}
        self.wait_pcie_idle()?;
        // BAR decode and mapping are retired before freeing any device RAM.
        // If either fails, retain the claim and published allocations.
        let offline=self.command&!(PCI_MASTER|PCI_IO|PCI_MEM);
        if !pci::set_command_checked(self.endpoint.device,offline){return Err(Error::Config);}
        self.wait_pcie_idle()?;
        let registers=self.registers.take().ok_or(Error::State)?;
        let unmapped=vmm::unmap_mmio_region(registers.base,BAR_BYTES);
        core::mem::forget(registers); // performed the unmap explicitly
        if !unmapped{return Err(Error::Mapping);}
        fence(Ordering::SeqCst);
        for ring in [&mut self.fw,&mut self.wm,&mut self.boot_rx,&mut self.data_tx,&mut self.data_rx,&mut self.later_rx]{
            // SAFETY: reset completed, saved register pointers cleared,
            // WFDMA disabled/idle, PCI mastering disabled/read back and PCIe
            // Transactions Pending clear in this exclusive owner session.
            unsafe{ring.retire()};
        }
        self.retired=true;
        Ok(())
    }
}
impl Drop for NativeIo{
    fn drop(&mut self){
        if !self.claimed{return;}
        // Drop of a published uncertain session MUST NOT free the pages or
        // release the device claim. DmaRegion retains published pages.
        // Transport's fail-closed Drop additionally retains this owner.
        if self.retired {
            CLAIMED.store(false,Ordering::Release);
        } else if self.command!=0 {
            let _=self.config_command(false);
        }
    }
}

impl TxIo for NativeIo {
    type Error=Error;

    fn initialize(&mut self,layout:&RingLayout)->Result<(u32,u32),Error>{
        if !self.claimed{self.claim()?;}
        if self.enabled||self.retired{return Err(Error::State);}
        let q=layout.queue;
        let bit=if q==Queue::Firmware{1}else{2};
        if self.initialized&bit!=0{return Err(Error::State);}
        let ring=self.tx_ring_mut(q);
        if ring.desc_base()!=layout.descriptor_base() || ring.buf_base()?!=layout.buffer_base()
            || ring.count!=q.descriptors(){return Err(Error::Queue);}
        ring.tx_reset()?;ring.expose();
        let base=ring.desc_base();let count=ring.count;
        let r=self.regs()?;let register=tx_regs(q.ring_id());
        r.program(register,base,count)?;
        let indices=(r.read(register+8)?,r.read(register+12)?);
        self.initialized|=bit;
        Ok(indices)
    }

    fn stage(&mut self,frame:&Frame,data:&[u8])->Result<(),Error>{
        if !self.enabled||self.retired{return Err(Error::State);}
        let ring=self.tx_ring(frame.queue);
        let i=frame.index;
        let address=ring.slot_address(i)?;
        if frame.buffer!=address
            || frame.descriptor_address!=ring.desc_base()+u32::from(i)*16
            || frame.descriptor[..4]!=address.to_le_bytes()
            || frame.descriptor[4..8]!=(((data.len() as u32)<<16)|(1<<30)).to_le_bytes()
            || frame.descriptor[8..]!=[0;8] {
            return Err(Error::Queue);
        }
        let dst=ring.slot_ptr(i,data.len())?;
        // SAFETY: Transport supplies only a host-owned slot; bounds checked
        // above. CPU copies borrowed validated data into private DMA backing.
        unsafe{copy_nonoverlapping(data.as_ptr(),dst,data.len())};
        ring.put_desc(i,&frame.descriptor)
    }

    fn publish(&mut self,q:Queue,producer:u16)->Result<(),Error>{
        if !self.enabled||self.retired||producer>=q.descriptors(){return Err(Error::State);}
        self.regs()?.publish(tx_regs(q.ring_id()),producer)
    }

    fn consumed(&mut self,q:Queue)->Result<u32,Error>{
        if !self.enabled||self.retired{return Err(Error::State);}
        let idx=self.regs()?.read(tx_regs(q.ring_id())+12)?;
        fence(Ordering::SeqCst);
        Ok(idx)
    }

    fn stop_and_verify(&mut self)->Result<(),Error>{self.stop()}
}

impl BootIo for NativeIo {
    fn initialize_rx(&mut self,layout:&rx::Layout)->Result<(u32,u32),Error>{
        if self.initialized!=3||self.enabled||self.retired{return Err(Error::State);}
        let ring=&mut self.boot_rx;
        if ring.desc_base()!=layout.descriptor_base()||ring.buf_base()?!=layout.buffer_base(){
            return Err(Error::Queue);
        }
        ring.expose();
        let base=ring.desc_base();let count=ring.count;
        let r=self.regs()?;let register=rx_regs(0);
        r.program(register,base,count)?;
        let indices=(r.read(register+8)?,r.read(register+12)?);
        self.initialized|=4;
        Ok(indices)
    }

    fn stage_rx(&mut self,d:&Posted)->Result<(),Error>{
        if self.initialized!=7||self.retired{return Err(Error::State);}
        let i=u16::from(d.index);let ring=&self.boot_rx;let address=ring.slot_address(i)?;
        if d.address!=address || d.descriptor_address!=ring.desc_base()+u32::from(i)*16
            || d.bytes[..4]!=address.to_le_bytes() || d.bytes[4..8]!=((ring.slot as u32)<<16).to_le_bytes()
            || d.bytes[8..]!=[0;8] {
            return Err(Error::Queue);
        }
        ring.put_desc(i,&d.bytes)
    }

    fn publish_rx(&mut self,producer:u8)->Result<(),Error>{
        if self.initialized!=7 || self.retired || producer>=rx::RING_COUNT{return Err(Error::State);}
        self.regs()?.publish(rx_regs(0),u16::from(producer))
    }

    fn begin_boot_dma(&mut self)->Result<(),Error>{
        if self.initialized!=7||self.enabled||self.retired{return Err(Error::State);}
        self.setup_auxiliary()?;
        let r=self.regs()?;
        if r.read(rx_regs(0)+8)?!=7{return Err(Error::Queue);}
        // Exact MT7921 (not MT7925) prefetch depth/base from vendor.
        for (port,base) in [(0,0x0u32),(2,0x40),(3,0x80),(4,0xc0),(5,0x100)]{
            r.exact(WFDMA+0x680+port*4,(base<<16)|4)?;
        }
        for (port,base) in [(0,0x140u32),(1,0x180),(2,0x1c0),(3,0x200),(4,0x240),
            (5,0x280),(6,0x2c0),(16,0x340),(17,0x380)]{
            r.exact(WFDMA+0x600+port*4,(base<<16)|4)?;
        }
        r.write(WFDMA+0x20c,u32::MAX)?; // reset TX DMA pointers only
        r.exact(WFDMA+0x2f0,0)?;
        for port in TX_PORTS {
            if r.read(tx_regs(port)+8)?!=0||r.read(tx_regs(port)+12)?!=0{return Err(Error::Queue);}
        }
        let config=(1<<6)|(1<<12)|(1<<30)|(1<<28)|(3<<4)|(1<<11)|(1<<13)|(1<<15)|(1<<21);
        r.update(GLO,0,config)?;
        if r.read(GLO)?&(GLO_ENABLE|GLO_BUSY|config)!=config{return Err(Error::Register);}
        fence(Ordering::SeqCst);
        // All ring pointers now belong to the guarded allocations and all
        // unused vendor-defined rings were cleared. Mastering is last.
        self.config_command(true)?;
        r.update(GLO,0,GLO_ENABLE)?;
        if r.read(GLO)?&GLO_ENABLE!=GLO_ENABLE{return Err(Error::Register);}
        r.update(0x2120,0,1<<1)?; // MT_WFDMA_DUMMY_CR / NEED_REINIT
        self.enabled=true;
        Ok(())
    }

    fn read_rx_desc(&mut self,index:u8)->Result<[u8;16],Error>{
        if !self.enabled||self.retired{return Err(Error::State);}
        self.boot_rx.read_desc(u16::from(index))
    }

    fn copy_rx(&mut self,index:u8,out:&mut[u8])->Result<(),Error>{
        if !self.enabled||self.retired{return Err(Error::State);}
        let i=u16::from(index);
        let d=self.boot_rx.read_desc(i)?;
        let ctrl=u32::from_le_bytes(d[4..8].try_into().unwrap());
        if ctrl>>31!=1 || ctrl&(1<<30)==0 || ctrl&((1<<12)|(1<<14))!=0
            || d[..4]!=self.boot_rx.slot_address(i)?.to_le_bytes()
            || ((ctrl>>16)&0x3fff) as usize!=out.len(){
            return Err(Error::Queue);
        }
        let ptr=self.boot_rx.slot_ptr(i,out.len())?;
        // SAFETY: completed descriptor ownership was checked again,
        // pointers derived only from owned DMA storage; no ring publication
        // occurs until this copy returns.
        unsafe{copy_nonoverlapping(ptr as *const u8,out.as_mut_ptr(),out.len())};
        fence(Ordering::SeqCst);
        Ok(())
    }

    fn poll_alternate_mcu(&mut self,out:&mut[u8;rx::RX_BYTES])->Result<Option<usize>,Error>{
        if !self.enabled||self.retired||self.later_rx.count!=512{return Err(Error::State);}
        let index=self.later_cursor.consumer();let reg=rx_regs(4);
        let cpu=self.regs()?.read(reg+8)?;let dma=self.regs()?.read(reg+12)?;
        fence(Ordering::SeqCst);
        let raw=self.later_rx.read_desc(index)?;let address=self.later_rx.slot_address(index)?;
        let completed=self.later_cursor.complete(cpu,dma,raw,address).map_err(|_|Error::Queue)?;
        let Some(token)=completed else{return Ok(None)};
        if self.later_rx.read_desc(token.consumer())?!=raw{return Err(Error::Queue);}
        let len=token.length();let ptr=self.later_rx.slot_ptr(token.consumer(),len)?;
        // Both actual DMA_IDX and DDONE, exact slot address and length were
        // checked. Source pointer derives only from owned DMA storage.
        unsafe{copy_nonoverlapping(ptr as *const u8,out.as_mut_ptr(),len)};
        fence(Ordering::SeqCst);
        self.later_rx.post_rx(token.spare())?;
        self.regs()?.publish(reg,token.next_producer())?;
        self.later_cursor.commit(token).map_err(|_|Error::Queue)?;
        Ok(Some(len))
    }

    fn now_ms(&self)->u64{monotonic_ns()/1_000_000}
    fn conn_on_misc(&mut self)->Result<u32,Error>{self.regs()?.read(CONN_MISC)}
}

#[derive(Debug)]
pub(crate) enum ProbeError {
    Prepare(Error),
    Boot(boot::Error<Error>),
    Stop { cause:boot::Error<Error>, prior:Option<boot::Error<Error>> },
}

/// Intended future entry, **not called or registered**. A successful return
/// would mean fresh READY and actual read-only NIC capability reply, with all DMA backing then
/// retired. It does not assert association or retain a running radio.
///
/// # Safety
/// VerifiedBar0::from_quiesced_resource requirements in full, plus the
/// caller must have authenticated the exact firmware/stepping pair and have
/// explicit authorization for the physical probe. No current platform
/// provider establishes these prerequisites.
pub(crate) unsafe fn probe_candidate(
    device:PciDevice,bar:PciBarInfo,patch:&[u8],wm:&[u8]
)->Result<capability::Capabilities,ProbeError>{
    let name=super::Chip::from_pci(device.vendor_id,device.device_id).map_or("MediaTek",super::Chip::name);
    let result=unsafe{probe_inner(device,bar,patch,wm)};
    if let Err(ref error)=result{
        crate::serial::write_record(|log|{
            match error {
                ProbeError::Prepare(Error::Build(e))=>{let _=write!(log,"[WIFI] {name} image plan {e:?}\r\n");}
                ProbeError::Prepare(e)=>{let _=write!(log,"[WIFI] {name} prepare {e:?}\r\n");}
                ProbeError::Boot(e)=>{let _=write!(log,"[WIFI] {name} boot {e:?}\r\n");}
                ProbeError::Stop{cause,prior}=>{let _=write!(log,"[WIFI] {name} DMA retained {cause:?} prior={prior:?}\r\n");}
            }
        });
    }
    result
}

unsafe fn probe_inner(
    device:PciDevice,bar:PciBarInfo,patch:&[u8],wm:&[u8]
)->Result<capability::Capabilities,ProbeError>{
    let verified=unsafe{VerifiedBar0::from_quiesced_resource(device,bar)}
        .map_err(ProbeError::Prepare)?;
    let mut probe=NativeIo::prepare(verified,patch,wm).map_err(ProbeError::Prepare)?;
    let outcome=(||{
        probe.initialize()?;
        loop {
            match probe.step()?{
                boot::Progress::ReadyObserved=>break,
                boot::Progress::Advanced=>{},
                boot::Progress::Waiting=>delay_ms(1).map_err(boot::Error::Io)?,
            }
        }
        probe.request_capabilities()?;
        loop{
            if let Some(c)=probe.poll_capabilities()?{return Ok(c);}
            delay_ms(1).map_err(boot::Error::Io)?;
        }
    })();
    match probe.retire(){
        Err(cause)=>Err(ProbeError::Stop{cause,prior:outcome.err()}),
        Ok(())=>{
            // A verified stop is the one path that returns adapter ownership.
            let (_,owner)=probe.into_retired().ok().expect("verified retirement");
            drop(owner);
            outcome.map_err(ProbeError::Boot)
        }
    }
}

// Anonymous compile-time type witness only; no runtime call, symbol export,
// boot command-line flag, or active diagnostic registration.
const _: unsafe fn(PciDevice,PciBarInfo,&[u8],&[u8])->Result<capability::Capabilities,ProbeError> = probe_candidate;
