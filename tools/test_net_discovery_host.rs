//! Production Ethernet discovery and legacy PIC route ownership.
#![allow(dead_code)]
#[path = "../kernel/src/drivers/virtio_split_ring.rs"]
mod virtio_split_ring;
#[allow(dead_code)]
#[path = "../kernel/src/drivers/virtio_pci_caps.rs"]
mod virtio_pci_caps;
#[allow(dead_code)]
#[path = "../kernel/src/drivers/virtio_modern_pci.rs"]
mod virtio_modern_pci;
use std::sync::{Mutex,atomic::{AtomicBool,AtomicU16,AtomicUsize,Ordering}};
static COMMAND:AtomicU16=AtomicU16::new(0);
static STICKY_MASTER: AtomicBool = AtomicBool::new(false);
static WRITES:Mutex<Vec<u16>>=Mutex::new(Vec::new());
static MMIO:AtomicUsize=AtomicUsize::new(0);
static PCIX_MMIO:AtomicUsize=AtomicUsize::new(0);
static EXTRA_DEVICES:AtomicBool=AtomicBool::new(false);
static DISCOVERY_LOCK:Mutex<()>=Mutex::new(());
static MAP_FAIL:AtomicBool=AtomicBool::new(false);
static UNMAPS:AtomicUsize=AtomicUsize::new(0);
static SERIAL: Mutex<String> = Mutex::new(String::new());
const PCIX_BAR: u32 = 0x120000;
fn serial_write(text: &str) { SERIAL.lock().unwrap().push_str(text); }
mod serial {
    pub fn write_dec(_:u64){} pub fn write_hex(_:u64,_:usize){} pub fn write_hex16(_:u16){}
    pub fn write_hex8(_:u8){} pub fn write_mac(_:u32,_:u32){}
}
mod sync {
    pub struct InterruptGuard;
    impl InterruptGuard {
        pub fn new() -> Self {
            let _ = crate::hal::pic();
            Self
        }
    }
    pub type IrqSafeSpinLock<T> = SpinLock<T>;
    pub struct SpinLock<T>(std::sync::Mutex<T>);
    impl<T> SpinLock<T>{pub const fn new(value:T)->Self{Self(std::sync::Mutex::new(value))} pub fn lock(&self)->std::sync::MutexGuard<'_,T>{self.0.lock().unwrap()} pub fn try_lock(&self)->Option<std::sync::MutexGuard<'_,T>>{self.0.try_lock().ok()}}
}
mod drivers {
    pub mod registry {pub enum DeviceClass{Network}pub fn register(_: &str,_:DeviceClass,_:&str){}}
    pub mod pci {
        use crate::{COMMAND,EXTRA_DEVICES,PCIX_BAR,WRITES,STICKY_MASTER,Ordering};
        #[derive(Clone,Copy)]pub struct PciDevice{pub bus:u8,pub device:u8,pub function:u8,pub class_code:u8,pub subclass:u8,pub prog_if:u8,pub vendor_id:u16,pub device_id:u16,pub interrupt_line:u8,pub interrupt_pin:u8,pub capabilities:PciCapabilities}
        #[derive(Clone,Copy)]pub struct PciCapabilities{pub first_pointer:u8,pub count:u8,pub has_msix:bool}
        #[derive(Clone,Copy,Debug,PartialEq,Eq)]pub enum PciBar{Memory32(u32),Memory64(u64),Io(u32),None}
        pub struct PciBarInfo{pub bar:PciBar,pub size:u64}
        pub fn scan(mut callback: impl FnMut(PciDevice)) {
            let controller = PciDevice {
                bus: 0, device: 4, function: 0, class_code: 2, subclass: 0, prog_if: 0,
                vendor_id: 0x8086, device_id: 0x100e, interrupt_line: 11, interrupt_pin: 1,
                capabilities: PciCapabilities { first_pointer: 0, count: 0, has_msix: false },
            };
            if EXTRA_DEVICES.load(Ordering::SeqCst) {
                callback(PciDevice { device: 1, device_id: 0x10d3, ..controller });
                callback(PciDevice { device: 2, device_id: 0x100c, ..controller });
                callback(PciDevice { device: 3, ..controller });
            }
            callback(controller);
        }
        pub fn read_bar_decoded(device: PciDevice, index: u8) -> PciBar {
            match (device.device, index) {
                (2, 0) => PciBar::Memory32(PCIX_BAR),
                (_, 0) => PciBar::Memory32(0x100000),
                _ => PciBar::None,
            }
        }
        pub fn read_bar_info(_:PciDevice,_:u8)->PciBarInfo{panic!("Intel discovery must not perform destructive BAR sizing")}
        pub fn read_assigned_memory_bar(device:PciDevice,index:u8)->Option<PciBar>{match read_bar_decoded(device,index){bar @ PciBar::Memory32(_) | bar @ PciBar::Memory64(_)=>Some(bar),_=>None}}
        pub fn probe_quiesced_memory_bar(_:PciDevice,_:u8,_:PciBar)->Option<PciBarInfo>{panic!("no controller reset in early discovery fixture")}

        pub fn read_assigned_io_bar(_:PciDevice,_:u8)->Option<u32>{None}
        pub fn probe_quiesced_io_bar(_:PciDevice,_:u8,_:u32)->Option<PciBarInfo>{panic!("no VirtIO device in this Intel discovery fixture")}
        pub fn set_command_checked(device:PciDevice,value:u16)->bool{set_command(device,value);command(device)==value}
        pub fn read_config(_:u8,device:u8,_:u8,offset:u8)->u32{if offset==0x2c && device != 3{0x11001af4}else{0}}
        pub fn virtio_cfg_access(_:PciDevice,_:crate::virtio_pci_caps::ConfigAccess,_:Option<u32>)->Option<u32>{panic!("no modern VirtIO device in Intel-only discovery fixture")}
        pub fn write_config(_: u8, _: u8, _: u8, _: u8, _: u32) {
            panic!("discovery must not write PCI configuration outside the command register")
        }
        pub fn message_interrupts_disabled(device: PciDevice) -> bool { device.device != 1 }
        pub fn command(_:PciDevice)->u16{COMMAND.load(Ordering::SeqCst)}
        pub fn set_command(device:PciDevice,value:u16){
            assert_ne!(device.device,1,"MSI-enabled Intel discovery must not touch PCI command");
            WRITES.lock().unwrap().push(value);
            let sticky=if STICKY_MASTER.load(Ordering::SeqCst){COMMAND.load(Ordering::SeqCst)&4}else{0};
            COMMAND.store(value|sticky,Ordering::SeqCst);
        }
    }
}
mod clock {
    pub const TICKS_PER_SECOND: u64 = 100;
    pub fn is_high_resolution() -> bool { panic!("discovery must not run device timers") }
    pub fn monotonic_ns() -> u64 { panic!("discovery must not run device timers") }
}
mod hal {
    use std::cell::Cell;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Pic {
        pub master_mask: u8,
        pub slave_mask: u8,
        pub slave_elcr: u8,
    }

    impl Pic {
        fn register(&mut self, port: u16) -> &mut u8 {
            match port {
                0x21 => &mut self.master_mask,
                0xa1 => &mut self.slave_mask,
                0x4d1 => &mut self.slave_elcr,
                _ => panic!("unexpected PIC port {port:#x}"),
            }
        }
    }

    thread_local! {
        pub static PIC: Cell<Option<Pic>> = const { Cell::new(None) };
    }

    pub fn pic() -> Pic {
        PIC.get().expect("discovery must not touch PIC state")
    }

    pub unsafe fn mmio_write32(_: *mut u32, _: u32) { panic!("discovery must not write device registers") }
    pub unsafe fn hal_inb(port: u16) -> u8 { *pic().register(port) }
    pub unsafe fn hal_outb(port: u16, value: u8) {
        let mut state = pic();
        *state.register(port) = value;
        PIC.set(Some(state));
    }
    pub unsafe fn hal_inw(_: u16) -> u16 { panic!("unexpected port read") }
    pub unsafe fn hal_inl(_: u16) -> u32 { panic!("unexpected port read") }
    pub unsafe fn hal_outw(_: u16, _: u16) { panic!("unexpected port write") }
    pub unsafe fn hal_outl(_: u16, _: u32) { panic!("unexpected port write") }
}
mod process {
    pub fn wake_poll_waiters() { panic!("discovery must not publish packet readiness") }
}
mod interrupts {
    pub fn defer_network_irq() { panic!("discovery must not publish IRQ work") }
}
mod syscall {
    pub const EAGAIN: i64 = -11;
    pub const EBUSY: i64 = -16;
    pub const EFBIG: i64 = -27;
    pub const EIO: i64 = -5;
    pub const ENOENT: i64 = -2;
    pub const ENOMEM: i64 = -12;
    pub const EOPNOTSUPP: i64 = -95;
    pub const EPIPE: i64 = -32;
}
mod memory {
    pub mod pmm {
        pub struct PhysicalAddress(pub usize);
        impl PhysicalAddress { pub fn as_usize(&self) -> usize { self.0 } }
        pub struct Pmm;
        pub fn get_pmm() -> Option<&'static Pmm> { panic!("discovery must not allocate DMA pages") }
        impl Pmm {
            pub fn alloc_contiguous_below(&self, _: usize, _: usize) -> Option<PhysicalAddress> { unreachable!() }
            pub fn free_frame(&self, _: PhysicalAddress) { unreachable!() }
        }
    }
    pub mod vmm {
        pub fn phys_to_virt(_: usize) -> usize { unreachable!() }
        use crate::{MMIO,MAP_FAIL,UNMAPS,COMMAND,Ordering,PCIX_BAR,PCIX_MMIO};
        pub fn map_mmio_region(physical: usize, bytes: usize) -> Option<usize> {
            assert_eq!(bytes, 0x6000, "map only the mandatory register header");
            assert_eq!(COMMAND.load(Ordering::SeqCst) & 4, 0, "discovery must not enable DMA");
            if MAP_FAIL.load(Ordering::SeqCst) {
                return None;
            }
            let backing = if physical == PCIX_BAR as usize { &PCIX_MMIO } else { &MMIO };
            Some(backing.load(Ordering::SeqCst))
        }
        pub fn unmap_mmio_region(_:usize,_:usize)->bool{assert_eq!(COMMAND.load(Ordering::SeqCst)&4,0);UNMAPS.fetch_add(1,Ordering::SeqCst);true}
    }
}
#[path = "../kernel/src/drivers/dma.rs"]
mod dma;

mod net {
    include!("../kernel/src/drivers/net.rs");

    #[test]
    fn shared_pic_cascade_stays_open_until_last_slave_irq_owner_closes() {
        use crate::hal::{pic, Pic, PIC};

        for initial_master in [0xf8, 0xfc] {
            for (first_line, second_line) in [(10, 11), (11, 10)] {
                let initial = Pic {
                    master_mask: initial_master,
                    slave_mask: 0xff,
                    slave_elcr: 0x24,
                };
                PIC.set(Some(initial));
                let first = LegacyRoute::open(first_line);
                let shared = LegacyRoute::open(first_line);
                let second = LegacyRoute::open(second_line);
                assert_eq!(pic(), Pic {
                    master_mask: 0xf8,
                    slave_mask: 0xf3,
                    slave_elcr: 0x2c,
                });

                // Another device changes unrelated PIC bits while the routes are open.
                let changed = Pic {
                    master_mask: 0xf9,
                    slave_mask: 0xe3,
                    slave_elcr: 0x6c,
                };
                PIC.set(Some(changed));
                drop(first);
                assert_eq!(pic(), changed);
                drop(shared);
                let first_bit = 1 << (first_line - 8);
                assert_eq!(pic(), Pic {
                    slave_mask: changed.slave_mask | first_bit,
                    slave_elcr: (changed.slave_elcr & !first_bit)
                        | (initial.slave_elcr & first_bit),
                    ..changed
                });
                drop(second);
                assert_eq!(pic(), Pic {
                    master_mask: initial_master | 1,
                    slave_mask: 0xef,
                    slave_elcr: 0x64,
                });
            }
        }
        PIC.set(None);
    }
}
#[test]
fn discovery_maps_only_registers_and_never_restores_ambient_bus_master() {
    let _guard = DISCOVERY_LOCK.lock().unwrap();
    let mut memory=vec![0u32;0x20000/4];
    MMIO.store(memory.as_mut_ptr() as usize,Ordering::SeqCst);
    for (status,map_failure,success) in [(2,false,true),(u32::MAX,false,false),(2,true,false)] {
        memory[8/4]=status;memory[0x5400/4]=0x12005452;memory[0x5404/4]=0x80005634;
        COMMAND.store(0x107,Ordering::SeqCst);WRITES.lock().unwrap().clear();UNMAPS.store(0,Ordering::SeqCst);MAP_FAIL.store(map_failure,Ordering::SeqCst);
        net::init();let snapshot=net::snapshot();assert_eq!(snapshot.total_nics,1);assert_eq!(snapshot.supported_nics,1);
        assert_eq!(snapshot.mmio_ready_nics,usize::from(success));assert_eq!(snapshot.mac_ready_nics,usize::from(success));
        assert_eq!(COMMAND.load(Ordering::SeqCst),0x103);
        assert!(WRITES.lock().unwrap().iter().all(|command|command&4==0));
        assert_eq!(UNMAPS.load(Ordering::SeqCst),usize::from(!map_failure));
        if success {
            let info = net::packet::info(0, 0).unwrap();
            assert_eq!(info.mac, [0x52, 0x54, 0, 0x12, 0x34, 0x56]);
            assert!(info.link_up);
            assert_eq!(info.next_record, 0);
            assert_eq!(COMMAND.load(Ordering::SeqCst) & 4, 0);
        } else {
            assert!(matches!(net::packet::info(0, 0), Err(syscall::EOPNOTSUPP)));
        }
    }
}

#[test]
fn discovery_skips_intel_controllers_which_cannot_open_a_packet_queue() {
    let _guard = DISCOVERY_LOCK.lock().unwrap();
    let mut working = vec![0u32; 0x20000 / 4];
    working[0x08 / 4] = 2;
    working[0x5400 / 4] = 0x12005452;
    working[0x5404 / 4] = 0x80005634;
    let mut pcix = working.clone();
    pcix[0x08 / 4] |= 1 << 13;
    pcix[0x5400 / 4] = 0x34005452;
    MMIO.store(working.as_mut_ptr() as usize, Ordering::SeqCst);
    PCIX_MMIO.store(pcix.as_mut_ptr() as usize, Ordering::SeqCst);
    COMMAND.store(0x103, Ordering::SeqCst);
    MAP_FAIL.store(false, Ordering::SeqCst);
    UNMAPS.store(0, Ordering::SeqCst);
    SERIAL.lock().unwrap().clear();

    EXTRA_DEVICES.store(true, Ordering::SeqCst);
    net::init();
    EXTRA_DEVICES.store(false, Ordering::SeqCst);

    let snapshot = net::snapshot();
    assert_eq!(snapshot.total_nics, 4);
    assert_eq!(snapshot.mac_ready_nics, 1);
    assert_eq!(UNMAPS.load(Ordering::SeqCst), 2, "MSI-enabled controller must be refused before mapping");
    let info = net::packet::info(0, 0).unwrap();
    assert_eq!(info.mac, [0x52, 0x54, 0, 0x12, 0x34, 0x56]);
    assert_eq!(net::packet::supports(1), Err(syscall::EOPNOTSUPP));
    let serial = SERIAL.lock().unwrap();
    for reason in ["unsupported-interrupts", "unsupported-pci-mode", "no-reset-bar"] {
        let failure = format!("[NET] probe failed kind=e1000 error={reason}\r\n");
        assert!(serial.contains(&failure), "missing probe failure {reason}");
    }
}

#[test]
fn unconfirmed_master_disable_never_maps_or_publishes_intel_device() {
    let _guard = DISCOVERY_LOCK.lock().unwrap();
    COMMAND.store(0x107, Ordering::SeqCst);
    STICKY_MASTER.store(true, Ordering::SeqCst);
    UNMAPS.store(0, Ordering::SeqCst);
    net::init();
    STICKY_MASTER.store(false, Ordering::SeqCst);
    let snapshot=net::snapshot();
    assert_eq!(snapshot.total_nics,1);
    assert_eq!(snapshot.mmio_ready_nics,0);
    assert_eq!(snapshot.mac_ready_nics,0);
    assert_eq!(net::packet::supports(0),Err(syscall::EOPNOTSUPP));
    assert_eq!(UNMAPS.load(Ordering::SeqCst),0);
    assert_ne!(COMMAND.load(Ordering::SeqCst)&4,0);
}
