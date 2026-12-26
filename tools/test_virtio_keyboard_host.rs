//! Independent PCI_CFG and RX-ring oracle for the production keyboard owner.
#![allow(dead_code)]
use std::{cell::RefCell, ptr::{read_volatile,write_volatile}};
const PAGE: usize=4096;
const MASTER:u16=4;
const INTX_OFF:u16=0x400;
#[path="../kernel/src/drivers/dma.rs"] mod dma;
#[path="../kernel/src/drivers/virtio_split_ring.rs"] mod virtio_split_ring;
#[path="../kernel/src/drivers/virtio_pci_caps.rs"] mod virtio_pci_caps;
#[path="../kernel/src/drivers/virtio_modern_pci.rs"] mod virtio_modern_pci;
#[path="../kernel/src/drivers/keyboard_queue.rs"] mod keyboard_queue;
#[path="../kernel/src/drivers/virtio_keyboard.rs"] mod driver;
use keyboard_queue::ScancodeQueue;

struct Allocation { phys:usize, words:Box<[u64]>, freed:Vec<bool> }
#[derive(Clone,Copy)]
struct Queue { size:u16, enabled:bool, addresses:[u32;6] }
impl Queue {fn new()->Self {Self{size:64,enabled:true,addresses:[0x123000,0,0x124000,0,0x125000,0]}}}
struct State {
 command:u16, status:u8, queue_select:usize, queues:[Queue;2], offered_page:usize, driver_page:usize, accepted:[u32;2],
 config_select:u8, config_subsel:u8, bitmap:[u8;128], bitmap_size:u8, generation:u8, generation_unstable:bool, config_extent:u32,
 reset_stuck:bool, master_stuck:bool, refuse_status_queue_address:bool, refuse_config:bool, allocation_limit:usize,
 allocations:Vec<Allocation>, keyboard:ScancodeQueue, serial:String, notifications:usize, isr_reads:usize,
}
impl State {
 fn new()->Self {
  let mut bitmap=[0u8;128]; for key in [1,2,28,30,42,44,57] {bitmap[key/8]|=1<<(key%8);}
  Self{command:7,status:15,queue_select:0,queues:[Queue::new(),Queue::new()],offered_page:0,driver_page:0,accepted:[0;2],config_select:0,config_subsel:0,bitmap,bitmap_size:8,generation:0,generation_unstable:false,config_extent:136,reset_stuck:false,master_stuck:false,refuse_status_queue_address:false,refuse_config:false,allocation_limit:usize::MAX,allocations:vec![],keyboard:ScancodeQueue::new(),serial:String::new(),notifications:0,isr_reads:0}
 }
 fn address(&mut self,phys:usize)->usize {
  let a=self.allocations.iter_mut().find(|a|phys>=a.phys&&phys<a.phys+a.words.len()*8).unwrap();
  assert!(!a.freed[(phys-a.phys)/PAGE]); a.words.as_mut_ptr() as usize+phys-a.phys
 }
 fn ring(&mut self,queue:usize)->(usize,usize,usize,usize){
  let q=self.queues[queue]; let n=q.size as usize;
  let desc=self.address(q.addresses[0] as usize);
  let avail=self.address(q.addresses[2] as usize);let used=self.address(q.addresses[4] as usize);
  // Independent split-ring geometry; never invoke production layout here.
  assert_eq!(avail,desc+16*n); assert_eq!(used,desc+((16*n+6+2*n+4095)&!4095));
  (desc,avail,used,n)
 }
 fn notify(&mut self,queue:usize) {
  assert_eq!(queue,0); assert_eq!(self.status,15); assert_eq!(self.accepted,[0,1]); assert_eq!(self.command&(MASTER|INTX_OFF),MASTER|INTX_OFF);
  assert!(self.queues.iter().all(|q|q.enabled));
  let (desc,avail,used,n)=self.ring(queue); let (_,status_avail,_,_)=self.ring(1);
  unsafe {
   assert_eq!(read_volatile(status_avail as *const u16),1);assert_eq!(read_volatile((status_avail+2) as *const u16),0);
   assert_eq!(read_volatile(avail as *const u16),1);
   assert_eq!(read_volatile((avail+2) as *const u16).wrapping_sub(read_volatile((used+2) as *const u16)),n as u16);
   for i in 0..n {let p=desc+i*16;assert_eq!(read_volatile((p+8)as*const u32),8);assert_eq!(read_volatile((p+12)as*const u16),2);assert_eq!(read_volatile((p+14)as*const u16),0);let _=self.address(read_volatile(p as*const u64)as usize);}
  }
  self.notifications+=1;
 }
 fn inject(&mut self,kind:u16,code:u16,value:u32,force_head:Option<usize>,length:u32) {
  let (desc,avail,used,n)=self.ring(0);
  unsafe {
   let ui=read_volatile((used+2)as*const u16); let ai=read_volatile((avail+2)as*const u16);assert_ne!(ui,ai);
   let head=force_head.unwrap_or(read_volatile((avail+4+2*(ui as usize%n))as*const u16)as usize);
   if head<n {
    let data=self.address(read_volatile((desc+head*16)as*const u64) as usize);
    write_volatile(data as*mut u16,kind.to_le());write_volatile((data+2)as*mut u16,code.to_le());write_volatile((data+4)as*mut u32,value.to_le());
   }
   let entry=used+4+8*(ui as usize%n);write_volatile(entry as*mut u32,head as u32);write_volatile((entry+4)as*mut u32,length);write_volatile((used+2)as*mut u16,ui.wrapping_add(1));
  }
 }
 fn key(&mut self,code:u16,val:u32){self.inject(1,code,val,None,8);}
 fn syn(&mut self){self.inject(0,0,0,None,8);}
 fn all_retired(&self)->bool {self.status==0&&self.command&MASTER==0&&self.queues.iter().all(|q|!q.enabled&&q.addresses==[0;6])}
 fn freed(&self)->usize {self.allocations.iter().map(|a|a.freed.iter().filter(|v|**v).count()).sum()}
 fn events(&mut self)->Vec<(u8,u8,bool)> {std::iter::from_fn(||self.keyboard.pop_event()).map(|e|(e.raw,e.modifiers,e.extended)).collect()}
}
thread_local!{static STATE:RefCell<State>=RefCell::new(State::new());}
fn state<T>(f:impl FnOnce(&mut State)->T)->T {STATE.with(|s|f(&mut s.borrow_mut()))}
fn reset(){state(|s|*s=State::new());}
fn candidate()->drivers::pci::PciDevice {drivers::pci::PciDevice{vendor_id:0x1af4,device_id:0x1052,bus:0,device:5,function:0}}
fn serial_write(s:&str){state(|st|st.serial.push_str(s));}
mod serial {
 pub struct Record(String);
 impl Record {pub fn write_fmt(&mut self,args:std::fmt::Arguments<'_>)->std::fmt::Result{std::fmt::Write::write_fmt(&mut self.0,args)}}
 pub fn write_record(f:impl FnOnce(&mut Record)){let mut r=Record(String::new());f(&mut r);crate::serial_write(&r.0);}
}
mod sync {
 pub struct SpinLock<T>(std::sync::Mutex<T>);
 impl<T> SpinLock<T>{pub const fn new(value:T)->Self{Self(std::sync::Mutex::new(value))}pub fn lock(&self)->std::sync::MutexGuard<'_,T>{self.0.lock().unwrap()}pub fn try_lock(&self)->Option<std::sync::MutexGuard<'_,T>>{self.0.try_lock().ok()}}
}
use drivers::{keyboard,pci};
mod drivers {
 pub mod keyboard {pub fn push_virtio_scancodes(events:&[(u8,bool)]){crate::state(|s|s.keyboard.push_virtio_scancodes(events));}}
 pub mod pci {
  use crate::{state,MASTER,INTX_OFF};
  #[derive(Clone,Copy)] pub struct PciDevice{pub vendor_id:u16,pub device_id:u16,pub bus:u8,pub device:u8,pub function:u8}
  pub fn command(_:PciDevice)->u16{state(|s|s.command)}
  pub fn set_command_checked(_:PciDevice,value:u16)->bool{
   state(|s|{if value&MASTER!=0{assert_eq!(s.status,11);assert_ne!(value&INTX_OFF,0); assert!(s.queues.iter().all(|q|q.enabled&&q.addresses[0]!=0));}
    s.command=if s.master_stuck&&s.command&MASTER!=0{value|MASTER}else{value};s.command==value})
  }
  pub fn for_each_device(mut f:impl FnMut(PciDevice)){f(crate::candidate());}
  pub fn read_config(_:u8,_:u8,_:u8,at:u8)->u32{state(|s|match at {
   0=>0x10521af4,4=>1<<20|u32::from(s.command),0x0c=>0,0x34=>0x40,
   0x10|0x14|0x18|0x1c|0x24=>0,0x20=>0x10000004,
   0x40=>0x01105009,0x44=>4,0x48=>0,0x4c=>0x1000,
   0x50=>0x02146409,0x54=>4,0x58=>0x3000,0x5c=>0x1000,0x60=>4,
   0x64=>0x03107409,0x68=>4,0x6c=>0x1000,0x70=>0x1000,
   0x74=>0x04108409,0x78=>4,0x7c=>0x2000,0x80=>s.config_extent,
   0x84=>0x05140009,
   _=>panic!("unexpected config offset {at:#x}"),
  })}
  pub fn virtio_cfg_access(_:PciDevice,access:crate::virtio_pci_caps::ConfigAccess,write:Option<u32>)->Option<u32>{
   assert_eq!((access.selector,access.bar),(0x84,4));
   state(|s|{
    let q=&mut s.queues[s.queue_select];
    match (access.offset,access.width,write){
     (0,4,Some(v))=>s.offered_page=v as usize,(0,4,None)=>return Some(s.offered_page as u32),
     (4,4,None)=>return Some(if s.offered_page==1{1}else{0x79000000}),
     (8,4,Some(v))=>s.driver_page=v as usize,(8,4,None)=>return Some(s.driver_page as u32),
     (12,4,Some(v))=>s.accepted[s.driver_page]=v,(12,4,None)=>return Some(s.accepted[s.driver_page]),
     (16|26,2,Some(v))=>assert_eq!(v,0xffff),(16|26,2,None)=>return Some(0xffff),
     (18,2,None)=>return Some(2),
     (20,1,Some(v))=>{if v==0 {assert_eq!(s.command&MASTER,0);if s.reset_stuck{return Some(0);}for q in &mut s.queues{q.enabled=false;}s.accepted=[0;2];}if v==15{assert_eq!(s.command&(MASTER|INTX_OFF),MASTER|INTX_OFF);assert!(s.queues.iter().all(|q|q.enabled));}s.status=v as u8;},
     (20,1,None)=>return Some(u32::from(s.status)),
     (21,1,None)=>{if s.generation_unstable{s.generation=s.generation.wrapping_add(1);}return Some(s.generation as u32);},
     (22,2,Some(v))=>{assert!(v<2);s.queue_select=v as usize;},(22,2,None)=>return Some(s.queue_select as u32),
     (24,2,None)=>return Some(q.size as u32),
     (28,2,Some(v))=>{assert_eq!(s.command&MASTER,0);assert_ne!(q.addresses[0],0);q.enabled=v==1;},(28,2,None)=>return Some(u32::from(q.enabled)),
     (30,2,None)=>return Some(s.queue_select as u32),
     (32..=52,4,None)=>return Some(q.addresses[(access.offset as usize-32)/4]),
     (32..=52,4,Some(v))=>{assert_eq!(s.command&MASTER,0);let i=(access.offset as usize-32)/4;
      if v!=0&&s.queue_select==1&&i==2&&s.refuse_status_queue_address{s.reset_stuck=true;return Some(0);}q.addresses[i]=v;},
     (0x1000,1,None)=>{s.isr_reads+=1;return Some(0)},
     (0x2000,1,Some(v))=>s.config_select=v as u8,(0x2000,1,None)=>return Some(if s.refuse_config {0}else{s.config_select as u32}),
     (0x2001,1,Some(v))=>s.config_subsel=v as u8,(0x2001,1,None)=>return Some(s.config_subsel as u32),
     (0x2002,1,None)=>{assert_eq!((s.config_select,s.config_subsel),(0x11,1));return Some(s.bitmap_size as u32)},
     (0x2008..=0x2087,1,None)=>{assert_eq!((s.config_select,s.config_subsel),(0x11,1));return Some(s.bitmap[(access.offset-0x2008)as usize] as u32)},
     (0x3000,2,Some(v))=>{assert_eq!(v,0);s.notify(0);},
     _=>panic!("unexpected device window {:?} {write:?}",access),
    } Some(0)
   })
  }
 }
}
mod memory {
 pub mod pmm {
  use crate::{state,Allocation,PAGE,MASTER};
  #[derive(Clone,Copy)]pub struct PhysicalAddress(pub usize);impl PhysicalAddress{pub fn as_usize(self)->usize{self.0}}
  pub struct Pmm;static PMM:Pmm=Pmm;pub fn get_pmm()->Option<&'static Pmm>{Some(&PMM)}
  impl Pmm {
   pub fn alloc_contiguous_below(&self,n:usize,end:usize)->Option<PhysicalAddress>{state(|s|{
    if s.allocations.len()>=s.allocation_limit{return None;}let phys=s.allocations.last().map_or(0x10_0000,|a|a.phys+a.words.len()*8);
    if phys+n*PAGE>end{return None;}s.allocations.push(Allocation{phys,words:vec![0u64;n*PAGE/8].into_boxed_slice(),freed:vec![false;n]});Some(PhysicalAddress(phys))
   })}
   pub fn free_frame(&self,a:PhysicalAddress){state(|s|{assert_eq!(s.command&MASTER,0);assert!(s.queues.iter().all(|q|!q.enabled&&q.addresses==[0;6]));let x=s.allocations.iter_mut().find(|x|a.0>=x.phys&&a.0<x.phys+x.words.len()*8).unwrap();let i=(a.0-x.phys)/PAGE;assert!(!x.freed[i]);x.freed[i]=true;});}
  }
 }
 pub mod vmm {pub fn phys_to_virt(p:usize)->usize{crate::state(|s|s.address(p))}}
}
fn close(mut d:driver::Device,reason:&str){d.offline(reason);drop(d);}
#[test]
fn exact_device_claim_and_two_real_rings(){reset();let d=driver::claim(candidate()).unwrap().unwrap();state(|s|{assert_eq!(s.notifications,1);assert_eq!(s.allocations.len(),3);assert_eq!(s.freed(),0);assert!(s.serial.contains("eventq=64 statusq=64 buffers=512B"));});close(d,"test");state(|s|{assert!(s.all_retired());assert_eq!(s.freed(),5);});}
#[test]
fn frame_delivery_split_poll_repeat_and_reposted_buffers(){reset();let mut d=driver::claim(candidate()).unwrap().unwrap();state(|s|{s.key(42,1);s.key(30,1);});d.drain().unwrap();state(|s|assert!(s.events().is_empty()));state(|s|s.syn());d.drain().unwrap();state(|s|assert_eq!(s.events(),[(0x2a,1,false),(0x1e,1,false)]));state(|s|{s.key(30,2);s.key(30,0);s.key(42,0);s.key(103,1);s.key(103,0);s.syn();});d.drain().unwrap();state(|s|{assert_eq!(s.events(),[(0x1e,1,false),(0x9e,1,false),(0xaa,0,false),(0x48,0,true),(0xc8,0,true)]);assert_eq!(s.notifications,4);});close(d,"test");}
#[test]
fn queue_ring_wrap_preserves_complete_input(){reset();state(|s|s.queues.iter_mut().for_each(|q|q.size=2));let mut d=driver::claim(candidate()).unwrap().unwrap();for i in 0..40{state(|s|{s.key(30,if i%2==0{1}else{0});s.syn();});d.drain().unwrap();state(|s|assert_eq!(s.events(),[(if i%2==0{0x1e}else{0x9e},0,false)]));}close(d,"test");}
#[test]
fn duplicate_or_invalid_head_or_length_never_delivers_batch(){for (head,len) in [(0,8),(64,8),(1,7),(1,9)]{reset();let mut d=driver::claim(candidate()).unwrap().unwrap();state(|s|{s.key(42,1);s.inject(0,0,0,Some(head),len);});let reason=d.drain().unwrap_err();state(|s|assert!(s.events().is_empty()));close(d,reason);state(|s|assert!(s.all_retired()));}}
#[test]
fn used_index_jump_has_no_event_delivery(){reset();let mut d=driver::claim(candidate()).unwrap().unwrap();state(|s|{let(_,_,used,_)=s.ring(0);unsafe{write_volatile((used+2)as*mut u16,65);}});let reason=d.drain().unwrap_err();assert_eq!(reason,"event used index");close(d,reason);state(|s|assert!(s.events().is_empty()));}
#[test]
fn real_owner_loss_releases_only_this_keyboard_source(){reset();let mut d=driver::claim(candidate()).unwrap().unwrap();state(|s|{s.keyboard.push(0x2a);s.keyboard.push_usb_scancodes(&[(0x1d,false)]);s.key(42,1);s.key(97,1);s.syn();});d.drain().unwrap();state(|s|{assert_eq!(s.keyboard.modifiers(),3);s.events();s.command&=!MASTER;});assert_eq!(d.drain(),Err("PCI ownership lost"));close(d,"PCI ownership lost");state(|s|{assert!(s.all_retired());assert_eq!(s.freed(),5);assert_eq!(s.events(),[(0xaa,3,false),(0x9d,3,true)]);assert_eq!(s.keyboard.modifiers(),3);s.keyboard.push(0xaa);s.keyboard.push_usb_scancodes(&[(0x9d,false)]);assert_eq!(s.keyboard.modifiers(),0);assert!(s.serial.contains("DMA retired; released_keys=2"));});}
#[test]
fn unconfirmed_reset_quarantines_all_backing_and_releases_keys(){reset();let mut d=driver::claim(candidate()).unwrap().unwrap();state(|s|{s.key(42,1);s.syn();});d.drain().unwrap();state(|s|{s.events();s.reset_stuck=true;});close(d,"lost");state(|s|{assert_eq!(s.freed(),0);assert_eq!(s.events(),[(0xaa,0,false)]);assert!(s.serial.contains("DMA quarantined; released_keys=1"));});}
#[test]
fn actual_nonkeyboard_bitmap_never_allocates_dma(){reset();state(|s|{s.bitmap=[0;128];s.bitmap[272/8]=1;s.bitmap_size=35;});assert!(driver::claim(candidate()).unwrap().is_none());state(|s|{assert!(s.all_retired());assert!(s.allocations.is_empty());assert_eq!(s.notifications,0);});}
#[test]
fn malformed_or_unstable_config_and_oversized_queue_fail_before_dma(){for mode in 0..5{reset();state(|s|match mode{0=>s.config_extent=135,1=>s.bitmap_size=129,2=>s.generation_unstable=true,3=>s.refuse_config=true,_=>s.queues[0].size=2048});assert!(driver::claim(candidate()).is_err());state(|s|{assert!(s.allocations.is_empty());assert_eq!(s.notifications,0);});}}
#[test]
fn partial_address_publication_unconfirmed_reset_never_frees_dma(){reset();state(|s|s.refuse_status_queue_address=true);assert!(driver::claim(candidate()).is_err());state(|s|{assert_eq!(s.freed(),0);assert_eq!(s.allocations.len(),3);assert_eq!(s.notifications,0);assert!(s.serial.contains("DMA quarantined"));});}
#[test]
fn unpublished_oom_releases_only_allocated_pages(){for limit in 0..3{reset();state(|s|s.allocation_limit=limit);assert!(driver::claim(candidate()).is_err());state(|s|{assert!(s.all_retired());assert_eq!(s.freed(),2*limit);assert_eq!(s.notifications,0);});}}
#[test]
fn actual_1024_size_has_bounded_18_page_budget_and_full_batch(){reset();state(|s|s.queues.iter_mut().for_each(|q|q.size=1024));let mut d=driver::claim(candidate()).unwrap().unwrap();state(|s|{assert_eq!(s.allocations.iter().map(|a|a.freed.len()).collect::<Vec<_>>(),[8,8,2]);for i in 0..512{s.key(30,if i%2==0{1}else{0});s.syn();}});d.drain().unwrap();state(|s|{assert_eq!(s.notifications,2);assert_eq!(s.keyboard.modifiers(),0);assert_eq!(s.events(),(0..63).map(|i|(if i%2==0{0x1e}else{0x9e},0,false)).collect::<Vec<_>>());});close(d,"test");state(|s|{assert!(s.all_retired());assert_eq!(s.freed(),18);});}
