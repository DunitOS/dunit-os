//! Exercise the real legacy and modern RNG driver and DMA owner with checked fake
//! registers, command transitions and device-written ring completions.
#![allow(dead_code)]
use std::{
    cell::RefCell,
    ptr::{read_volatile, write_volatile},
};
const BASE: u16 = 0xc100;
const PAGE: usize = 4096;
const MASTER: u16 = 4;
const INTX_OFF: u16 = 0x400;

#[path = "../kernel/src/drivers/dma.rs"]
mod dma;
#[path = "../kernel/src/drivers/virtio_split_ring.rs"]
mod virtio_split_ring;
#[path = "../kernel/src/drivers/virtio_pci_caps.rs"]
mod virtio_pci_caps;
#[path = "../kernel/src/drivers/virtio_modern_pci.rs"]
mod virtio_modern_pci;
#[derive(Clone, Copy)]
enum Completion {
    Full,
    Partial(usize),
    Zero,
    Oversize,
    BadHead,
    Jump,
    Timeout,
    PartialThenTimeout,
}

struct Allocation {
    phys: usize,
    words: Box<[u64]>,
    freed: Vec<bool>,
}
struct ModernRng {
    device_page: usize,
    driver_page: usize,
    accepted: [u32;2],
    addresses: [u32;6],
    enabled: bool,
    refuse_feature: bool,
    bad_notify: bool,
    partial_address: bool,
}
impl ModernRng {
    fn new() -> Self { Self {device_page:0,driver_page:0,accepted:[0;2],addresses:[0x123000,0,0x124000,0,0x125000,0],enabled:true,refuse_feature:false,bad_notify:false,partial_address:false} }
}
struct State {
    modern: Option<ModernRng>,
    command: u16,
    status: u8,
    size: u16,
    pfn: u32,
    guest: u32,
    irq_enabled: bool,
    short_bar: bool,
    refuse_pfn: bool,
    refuse_ok: bool,
    reset_stuck: bool,
    master_stuck: bool,
    allocation_limit: usize,
    allocations: Vec<Allocation>,
    completion: Completion,
    notifications: usize,
    mixed: Vec<u8>,
    serial: String,
}
impl State {
    fn new() -> Self {
        Self {
            modern: None,
            command: 7,
            status: 0,
            size: 1024,
            pfn: 0,
            guest: 0,
            irq_enabled: false,
            short_bar: false,
            refuse_pfn: false,
            refuse_ok: false,
            reset_stuck: false,
            master_stuck: false,
            allocation_limit: usize::MAX,
            allocations: vec![],
            completion: Completion::Full,
            notifications: 0,
            mixed: vec![],
            serial: String::new(),
        }
    }
    fn address(&mut self, phys: usize) -> usize {
        let a = self
            .allocations
            .iter_mut()
            .find(|a| phys >= a.phys && phys < a.phys + a.words.len() * 8)
            .unwrap();
        assert!(!a.freed[(phys - a.phys) / PAGE]);
        a.words.as_mut_ptr() as usize + phys - a.phys
    }
    fn freed(&self) -> usize {
        self.allocations
            .iter()
            .map(|a| a.freed.iter().filter(|&&b| b).count())
            .sum()
    }
    fn notify(&mut self) {
        assert_ne!(self.command & MASTER, 0);
        let phys = if let Some(m) = self.modern.as_ref() {
            assert_eq!(self.status,15); assert!(m.enabled); assert_eq!(m.accepted,[0,1]);
            (u64::from(m.addresses[0]) | (u64::from(m.addresses[1]) << 32)) as usize
        } else { assert_eq!(self.status,7); self.pfn as usize * PAGE };
        let ring = self.address(phys);
        let size = usize::from(self.size);
        // Independent legacy-layout oracle, not the production helper.
        let avail = ring + 16 * size;
        let used = ring + ((16 * size + 4 + 2 * size + 2 + 4095) & !4095);
        self.notifications += 1;
        unsafe {
            let ai = read_volatile((avail + 2) as *const u16);
            let ui = read_volatile((used + 2) as *const u16);
            assert_eq!(ai, ui.wrapping_add(1));
            assert_eq!(
                read_volatile((avail + 4 + 2 * (ui as usize % size)) as *const u16),
                0
            );
            let phys = read_volatile(ring as *const u64) as usize;
            let len = read_volatile((ring + 8) as *const u32) as usize;
            assert_eq!(read_volatile((ring + 12) as *const u16), 2);
            let completion = self.completion;
            if matches!(completion, Completion::Timeout)
                || matches!(completion, Completion::PartialThenTimeout) && self.notifications > 1
            {
                return;
            }
            let n = match completion {
                Completion::Partial(n) => len.min(n),
                Completion::PartialThenTimeout => 3,
                Completion::Zero => 0,
                Completion::Oversize => len + 1,
                _ => len,
            };
            let data = self.address(phys);
            for i in 0..n.min(len) {
                write_volatile((data + i) as *mut u8, 0xa5);
            }
            let record = used + 4 + 8 * (ui as usize % size);
            write_volatile(
                record as *mut u32,
                if matches!(completion, Completion::BadHead) {
                    1
                } else {
                    0
                },
            );
            write_volatile((record + 4) as *mut u32, n as u32);
            write_volatile(
                (used + 2) as *mut u16,
                ui.wrapping_add(if matches!(completion, Completion::Jump) {
                    2
                } else {
                    1
                }),
            );
        }
    }
}
thread_local! { static STATE:RefCell<State>=RefCell::new(State::new()); }
fn state<T>(f: impl FnOnce(&mut State) -> T) -> T {
    STATE.with(|s| f(&mut s.borrow_mut()))
}
fn reset() {
    state(|s| *s = State::new());
}
fn serial_write(s: &str) {
    state(|st| st.serial.push_str(s));
}
mod serial {
    pub struct Record(String);
    impl Record {
        pub fn write_fmt(&mut self, args: std::fmt::Arguments<'_>) -> std::fmt::Result {
            std::fmt::Write::write_fmt(&mut self.0, args)
        }
    }
    pub fn write_record(f: impl FnOnce(&mut Record)) {
        let mut r = Record(String::new());
        f(&mut r);
        crate::serial_write(&r.0);
    }
}
mod entropy {
    pub const TRUSTED_SEED_BYTES: usize = 64;
    pub fn accept_virtio_seed(v: &[u8; TRUSTED_SEED_BYTES]) {
        crate::state(|s| s.mixed.extend_from_slice(v));
    }
}
mod clock {
    #[derive(Clone, Copy)]
    pub struct Deadline;
    impl Deadline {
        pub fn after_ms(_: u64) -> Self {
            Self
        }
        pub fn expired(self) -> bool {
            false
        }
    }
    pub fn is_high_resolution() -> bool {
        false
    }
}
mod sync {
    pub struct SpinLock<T>(std::sync::Mutex<T>);
    impl<T> SpinLock<T> {
        pub const fn new(value: T) -> Self {
            Self(std::sync::Mutex::new(value))
        }
        pub fn lock(&self) -> std::sync::MutexGuard<'_, T> {
            self.0.lock().unwrap()
        }
    }
}
mod drivers {
    pub mod pci {
        use crate::{state, BASE, INTX_OFF, MASTER};
        #[derive(Clone, Copy)]
        pub struct PciDevice {
            pub vendor_id: u16,
            pub device_id: u16,
            pub header_type: u8,
            pub bus: u8,
            pub device: u8,
            pub function: u8,
        }
        pub enum PciBar {
            Io(u32),
            Memory32(u32),
        }
        pub struct PciBarInfo {
            pub bar: PciBar,
            pub size: u64,
        }
        pub fn message_interrupts_disabled(_: PciDevice) -> bool {
            state(|s| !s.irq_enabled)
        }
        pub fn command(_: PciDevice) -> u16 {
            state(|s| s.command)
        }
        pub fn set_command(_: PciDevice, value: u16) {
            state(|s| {
                if value & MASTER != 0 {
                    if let Some(m)=s.modern.as_ref() {assert_ne!(m.addresses[0],0);assert!(m.enabled);assert_eq!(s.status,11);}
                    else {assert_ne!(s.pfn,0);assert_eq!(s.status,3);}
                    assert_ne!(value & INTX_OFF, 0);
                }
                s.command = if s.master_stuck && s.command & MASTER != 0 {
                    value | MASTER
                } else {
                    value
                };
            });
        }
        pub fn set_command_checked(d:PciDevice,value:u16)->bool { set_command(d,value); command(d)==value }
        pub fn read_config(_:u8,_:u8,_:u8,at:u8)->u32 {
            state(|s| {
                // No device-specific config capability is present in this
                // conforming entropy-only model; ownership must not invent one.
                if s.modern.is_none() { return u32::MAX; }
                match at {
                    0=>0x10441af4,4=>1<<20|u32::from(s.command),0x0c=>0,0x34=>0x40,
                    0x10|0x14|0x18|0x1c|0x24=>0,0x20=>0x10000004,
                    0x40=>0x01105009,0x44=>4,0x48=>0,0x4c=>0x1000,
                    0x50=>0x02146409,0x54=>4,0x58=>0x3000,0x5c=>0x1000,0x60=>4,
                    0x64=>0x03107409,0x68=>4,0x6c=>0x1000,0x70=>0x1000,
                    0x74=>if s.irq_enabled {0x05148809}else{0x05140009},0x88=>0x00010005,
                    _=>panic!("entropy capability discovery read forbidden field {at:#x}"),
                }
            })
        }
        pub fn virtio_cfg_access(_:PciDevice,access:crate::virtio_pci_caps::ConfigAccess,write:Option<u32>)->Option<u32> {
            assert_eq!((access.selector,access.bar),(0x74,4));
            state(|s| {
                let m=s.modern.as_mut().expect("modern-only capability access");
                match (access.offset,access.width,write) {
                    (0,4,Some(v))=>m.device_page=v as usize,(0,4,None)=>return Some(m.device_page as u32),
                    (4,4,None)=>return Some(if m.device_page==1 {1}else{0x79000000}),
                    (8,4,Some(v))=>m.driver_page=v as usize,(8,4,None)=>return Some(m.driver_page as u32),
                    (12,4,Some(v))=>m.accepted[m.driver_page]=v,(12,4,None)=>return Some(m.accepted[m.driver_page]),
                    (16|26,2,Some(v))=>assert_eq!(v,0xffff),(16|26,2,None)=>return Some(0xffff),
                    (18,2,None)=>return Some(1),
                    (20,1,Some(v))=>{if v==0 {assert_eq!(s.command&MASTER,0);if s.reset_stuck{return Some(0);}m.enabled=false;m.accepted=[0;2];}
                        if v==15 {assert_eq!(s.command&(MASTER|INTX_OFF),MASTER|INTX_OFF);assert!(m.enabled);}
                        s.status=if v==15&&s.refuse_ok {11}else if m.refuse_feature&&v&8!=0 {3}else{v as u8};},
                    (20,1,None)=>return Some(u32::from(s.status)),
                    (22,2,Some(v))=>assert_eq!(v,0),(22,2,None)=>return Some(0),
                    (24,2,None)=>return Some(u32::from(s.size)),(28,2,None)=>return Some(u32::from(m.enabled)),
                    (28,2,Some(v))=>{assert_eq!(s.command&MASTER,0);assert_ne!(m.addresses[0],0);m.enabled=v==1;},
                    (30,2,None)=>return Some(if m.bad_notify {65535}else{0}),
                    (32..=52,4,None)=>return Some(m.addresses[(access.offset as usize-32)/4]),
                    (32..=52,4,Some(v))=>{assert_eq!(s.command&MASTER,0);let i=(access.offset as usize-32)/4;
                        if v!=0&&i==0&&s.refuse_pfn {return Some(0);}
                        if v!=0&&i==2&&m.partial_address {s.reset_stuck=true;return Some(0);}m.addresses[i]=v;},
                    (0x1000,1,None)=>return Some(0),
                    (0x3000,2,Some(v))=>{assert_eq!(v,0);s.notify();},
                    _=>panic!("unexpected entropy PCI_CFG window {:?} {write:?}",access),
                }
                Some(0)
            })
        }
        pub fn read_bar_info(_: PciDevice, _: u8) -> PciBarInfo {
            state(|s| {
                assert_eq!(s.command & MASTER, 0);
                assert!(s.modern.is_none(),"modern transport must not size a BAR");
                PciBarInfo {
                    bar: PciBar::Io(BASE as u32),
                    size: if s.short_bar { 16 } else { 32 },
                }
            })
        }
        pub fn for_each_device(mut f: impl FnMut(PciDevice)) {
            let mut d=crate::candidate(); if state(|s|s.modern.is_some()){d.device_id=0x1044;} f(d);
        }
    }
}
fn candidate() -> drivers::pci::PciDevice {
    drivers::pci::PciDevice {
        vendor_id: 0x1af4,
        device_id: 0x1005,
        header_type: 0,
        bus: 0, device: 5, function: 0,
    }
}
fn modern_candidate() -> drivers::pci::PciDevice {
    let mut d=candidate();d.device_id=0x1044;
    state(|s| {s.modern=Some(ModernRng::new());s.status=15;});d
}
mod memory {
    pub mod pmm {
        use crate::{state, Allocation, MASTER, PAGE};
        #[derive(Clone, Copy)]
        pub struct PhysicalAddress(pub usize);
        impl PhysicalAddress {
            pub fn as_usize(self) -> usize {
                self.0
            }
        }
        pub struct Pmm;
        static PMM: Pmm = Pmm;
        pub fn get_pmm() -> Option<&'static Pmm> {
            Some(&PMM)
        }
        impl Pmm {
            pub fn alloc_contiguous_below(&self, n: usize, end: usize) -> Option<PhysicalAddress> {
                state(|s| {
                    if s.allocations.len() >= s.allocation_limit {
                        return None;
                    }
                    let phys = s
                        .allocations
                        .last()
                        .map_or(0x10_0000, |a| a.phys + a.words.len() * 8);
                    if phys + n * PAGE > end {
                        return None;
                    }
                    s.allocations.push(Allocation {
                        phys,
                        words: vec![0u64; n * PAGE / 8].into_boxed_slice(),
                        freed: vec![false; n],
                    });
                    Some(PhysicalAddress(phys))
                })
            }
            pub fn free_frame(&self, a: PhysicalAddress) {
                state(|s| {
                    assert_eq!(s.command & MASTER, 0);
                    if let Some(m)=s.modern.as_ref() {assert_eq!(m.addresses,[0;6]);assert!(!m.enabled);}
                    let x = s
                        .allocations
                        .iter_mut()
                        .find(|x| a.0 >= x.phys && a.0 < x.phys + x.words.len() * 8)
                        .unwrap();
                    let i = (a.0 - x.phys) / PAGE;
                    assert!(!x.freed[i]);
                    x.freed[i] = true;
                })
            }
        }
    }
    pub mod vmm {
        pub fn phys_to_virt(p: usize) -> usize {
            crate::state(|s| s.address(p))
        }
    }
}
mod hal {
    use crate::{state, BASE};
    pub unsafe fn hal_inb(p: u16) -> u8 {
        assert_eq!(p - BASE, 0x12);
        state(|s| s.status)
    }
    pub unsafe fn hal_inw(p: u16) -> u16 {
        assert_eq!(p - BASE, 0x0c);
        state(|s| s.size)
    }
    pub unsafe fn hal_inl(p: u16) -> u32 {
        state(|s| match p - BASE {
            0 => 0x7900_0000,
            4 => s.guest,
            8 => s.pfn,
            _ => panic!("unexpected inl"),
        })
    }
    pub unsafe fn hal_outb(p: u16, v: u8) {
        assert_eq!(p - BASE, 0x12);
        state(|s| {
            if v == 0 {
                if !s.reset_stuck {
                    s.status = 0;
                    s.pfn = 0;
                    s.guest = 0;
                }
            } else if v == 7 && s.refuse_ok {
                s.status = 3;
            } else {
                s.status = v;
            }
        });
    }
    pub unsafe fn hal_outw(p: u16, v: u16) {
        assert_eq!(v, 0);
        match p - BASE {
            0x0e => {}
            0x10 => state(|s| s.notify()),
            _ => panic!("unexpected outw"),
        }
    }
    pub unsafe fn hal_outl(p: u16, v: u32) {
        state(|s| match p - BASE {
            4 => s.guest = v,
            8 => {
                if !s.refuse_pfn {
                    s.pfn = v;
                }
            }
            _ => panic!("unexpected outl"),
        })
    }
}

mod rng {
    include!("../kernel/src/drivers/virtio_rng.rs");
    use crate::{candidate, modern_candidate, reset, state, Completion, INTX_OFF, MASTER};

    #[test]
    fn native_size_1024_allocates_eight_pages_and_returns_exact_device_data() {
        reset();
        let mut dev = init_device(candidate()).unwrap();
        assert_eq!(dev.layout.size(), 1024);
        assert_eq!(dev.layout.bytes(), 28678);
        let mut output = [0; 512];
        assert_eq!(read_up_to(&mut dev, &mut output), 512);
        assert_eq!(output, [0xa5; 512]);
        state(|s| {
            assert_eq!(s.guest, 0);
            assert_eq!(s.allocations[0].freed.len(), 8);
            assert_eq!(s.allocations[1].freed.len(), 1);
            assert_eq!(s.notifications, 2);
            assert_ne!(s.command & MASTER, 0);
            assert_ne!(s.command & INTX_OFF, 0);
            assert!(s.allocations[1].words.iter().all(|&x| x == 0));
        });
        offline(&mut dev, "test stop");
        assert_eq!(state(|s| s.freed()), 9);
    }

    #[test]
    fn queue_size_and_bar_and_transport_are_checked_before_dma() {
        for size in [0, 3, 2048, 65535] {
            reset();
            state(|s| s.size = size);
            assert!(init_device(candidate()).is_err());
            state(|s| {
                assert!(s.allocations.is_empty());
                assert_eq!(s.command & MASTER, 0);
            });
        }
        reset();
        state(|s| s.short_bar = true);
        assert!(init_device(candidate()).is_err());
        let mut modern = candidate();
        modern.device_id = 0x1044;
        reset();
        assert!(init_device(modern).is_err());
        reset();
        state(|s| s.irq_enabled = true);
        assert!(init_device(candidate()).is_err());
    }

    #[test]
    fn unpublished_oom_releases_only_allocated_pages() {
        reset();
        state(|s| s.allocation_limit = 1);
        assert!(init_device(candidate()).is_err());
        assert_eq!(state(|s| s.freed()), 8);
    }

    #[test]
    fn refused_publication_resets_and_retires_dma() {
        for pfn in [true, false] {
            reset();
            state(|s| {
                s.refuse_pfn = pfn;
                s.refuse_ok = !pfn;
            });
            assert!(init_device(candidate()).is_err());
            assert_eq!(state(|s| s.freed()), 9);
            assert_eq!(state(|s| s.command & MASTER), 0);
        }
    }

    #[test]
    fn bad_completion_never_returns_entropy_and_confirmed_reset_releases() {
        for c in [
            Completion::Zero,
            Completion::Oversize,
            Completion::BadHead,
            Completion::Jump,
            Completion::Timeout,
        ] {
            reset();
            let mut d = init_device(candidate()).unwrap();
            state(|s| s.completion = c);
            let mut out = [0x55; 64];
            assert_eq!(read_up_to(&mut d, &mut out), 0);
            assert_eq!(out, [0x55; 64]);
            assert!(d.failed);
            assert_eq!(state(|s| s.freed()), 9);
            assert_eq!(read_up_to(&mut d, &mut out), 0);
            assert_eq!(state(|s| s.notifications), 1);
        }
    }

    #[test]
    fn unconfirmed_reset_or_bus_master_stop_quarantines_all_memory() {
        for reset_stuck in [true, false] {
            reset();
            let mut d = init_device(candidate()).unwrap();
            state(|s| {
                s.completion = Completion::Timeout;
                s.reset_stuck = reset_stuck;
                s.master_stuck = !reset_stuck;
            });
            let mut out = [0x55; 64];
            assert_eq!(read_up_to(&mut d, &mut out), 0);
            assert_eq!(out, [0x55; 64]);
            assert_eq!(state(|s| s.freed()), 0);
            assert!(state(|s| s.serial.contains("DMA quarantined")));
        }
    }

    #[test]
    fn short_valid_completions_are_accumulated_and_wrapping_is_correct() {
        reset();
        let mut d = init_device(candidate()).unwrap();
        d.avail_idx = u16::MAX;
        d.used_idx = u16::MAX;
        let ring = d.dma.as_ref().unwrap().queue.virtual_address();
        unsafe {
            std::ptr::write_volatile((ring + d.layout.used() + 2) as *mut u16, u16::MAX);
        }
        state(|s| s.completion = Completion::Partial(7));
        let mut out = [0; 64];
        assert_eq!(read_up_to(&mut d, &mut out), 64);
        assert_eq!(out, [0xa5; 64]);
        assert_eq!(d.used_idx, 9);
        assert_eq!(d.avail_idx, 9);
        offline(&mut d, "test stop");
    }

    #[test]
    fn incomplete_initial_seed_is_not_published_or_fabricated() {
        for modern in [false,true] {
            reset();
            // Only this host test invokes the one-shot initializer. Simulate a
            // separate boot for each transport, never reset this in production.
            STARTED.store(false, Ordering::Release);
            if modern { let _ = modern_candidate(); }
            state(|s| s.completion = Completion::PartialThenTimeout);
            init();
            assert!(RNG0.lock().is_none());
            let mut out = [0x55; 8];
            assert_eq!(try_fill_bytes(&mut out), 0);
            assert_eq!(out, [0x55; 8]);
            init(); // stale/unconfirmed startup can never be reclaimed by init
            state(|s| {
                assert!(s.mixed.is_empty());
                assert!(s.serial.contains("unavailable initial_bytes=3B"));
                assert!(!s.serial.contains("ready queue_size="));
                assert_eq!(s.freed(), 9);
                assert_eq!(s.notifications,2);
                assert_eq!(s.allocations.len(),2);
            });
        }
    }
    #[test]
    fn modern_without_device_config_delivers_exact_bytes_and_erases() {
        reset(); let d=modern_candidate();
        // A nonzero-config owner must refuse this same no-config device
        // before any ownership mutation. Only entropy requests zero bytes.
        assert!(Owner::claim(d,MODERN_ID,8).is_err());
        state(|s|{assert_eq!(s.command,7);assert!(s.allocations.is_empty());});
        let mut d=init_modern(d).unwrap();assert_eq!(d.layout.size(),1024);
        let mut out=[0u8;512]; assert_eq!(read_up_to(&mut d,&mut out),512); assert_eq!(out,[0xa5;512]);
        state(|s|{let m=s.modern.as_ref().unwrap();assert_eq!(m.accepted,[0,1]);assert_eq!(s.notifications,2);assert!(m.enabled);assert!(s.allocations[1].words.iter().all(|&x|x==0));});
        offline(&mut d,"test modern stop");state(|s|{assert_eq!(s.freed(),9);assert_eq!(s.modern.as_ref().unwrap().addresses,[0;6]);assert_eq!(s.command&MASTER,0);});
    }
    #[test]
    fn modern_short_positive_then_timeout_preserves_only_actual_prefix() {
        reset(); let mut d=init_modern(modern_candidate()).unwrap();state(|s|s.completion=Completion::PartialThenTimeout);
        let mut out=[0x55;64]; assert_eq!(read_up_to(&mut d,&mut out),3); assert_eq!(&out[..3],&[0xa5;3]);assert_eq!(&out[3..],&[0x55;61]);assert!(d.failed);
        assert_eq!(read_up_to(&mut d,&mut out),0);state(|s|{assert_eq!(s.notifications,2);assert_eq!(s.freed(),9);assert_eq!(s.modern.as_ref().unwrap().addresses,[0;6]);});
    }
    #[test]
    fn modern_bad_completion_or_lost_bme_returns_no_new_entropy() {
        for mode in 0..5 {reset();let mut d=init_modern(modern_candidate()).unwrap();state(|s|match mode{0=>s.completion=Completion::Zero,1=>s.completion=Completion::Oversize,2=>s.completion=Completion::BadHead,3=>s.completion=Completion::Jump,_=>s.command&=!MASTER});
            let mut out=[0x55;64];assert_eq!(read_up_to(&mut d,&mut out),0);assert_eq!(out,[0x55;64]);assert!(d.failed);assert_eq!(read_up_to(&mut d,&mut out),0);
            state(|s|{assert_eq!(s.freed(),9);assert_eq!(s.notifications,usize::from(mode!=4));});}
    }
    #[test]
    fn modern_unconfirmed_partial_pointer_or_reset_keeps_all_dma() {
        reset();let d=modern_candidate();state(|s|s.modern.as_mut().unwrap().partial_address=true);assert!(init_modern(d).is_err());
        state(|s|{assert_eq!(s.freed(),0);assert_eq!(s.allocations.len(),2);assert_ne!(s.modern.as_ref().unwrap().addresses[0],0);assert_eq!(s.command&MASTER,0);});
        reset();let mut d=init_modern(modern_candidate()).unwrap();state(|s|{s.reset_stuck=true;s.completion=Completion::Timeout;});let mut out=[0x55;64];assert_eq!(read_up_to(&mut d,&mut out),0);assert_eq!(out,[0x55;64]);assert_eq!(state(|s|s.freed()),0);
    }
    #[test]
    fn modern_invalid_features_irq_or_notify_refuses_before_dma() {
        for mode in 0..4 {reset();let d=modern_candidate();state(|s| match mode{0=>s.irq_enabled=true,1=>s.modern.as_mut().unwrap().refuse_feature=true,2=>s.modern.as_mut().unwrap().bad_notify=true,_=>s.size=2048});assert!(init_modern(d).is_err());
            state(|s|{assert!(s.allocations.is_empty());if mode!=0 {assert_eq!(s.command&MASTER,0);}else{assert_eq!(s.command,7);}});}
    }

}
