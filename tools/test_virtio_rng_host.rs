//! Exercise the real legacy RNG driver and DMA owner with checked fake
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
struct State {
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
        assert_eq!(self.status, 7);
        let ring = self.address(self.pfn as usize * PAGE);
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
    pub fn mix_hardware_bytes(v: &[u8]) {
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
                    assert_ne!(s.pfn, 0);
                    assert_eq!(s.status, 3);
                    assert_ne!(value & INTX_OFF, 0);
                }
                s.command = if s.master_stuck && s.command & MASTER != 0 {
                    value | MASTER
                } else {
                    value
                };
            });
        }
        pub fn read_bar_info(_: PciDevice, _: u8) -> PciBarInfo {
            state(|s| {
                assert_eq!(s.command & MASTER, 0);
                PciBarInfo {
                    bar: PciBar::Io(BASE as u32),
                    size: if s.short_bar { 16 } else { 32 },
                }
            })
        }
        pub fn for_each_device(mut f: impl FnMut(PciDevice)) {
            f(crate::candidate());
        }
    }
}
fn candidate() -> drivers::pci::PciDevice {
    drivers::pci::PciDevice {
        vendor_id: 0x1af4,
        device_id: 0x1005,
        header_type: 0,
    }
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
    use crate::{candidate, reset, state, Completion, INTX_OFF, MASTER};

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
        reset();
        state(|s| s.completion = Completion::PartialThenTimeout);
        init();
        assert!(RNG0.lock().is_none());
        let mut out = [0x55; 8];
        assert_eq!(try_fill_bytes(&mut out), 0);
        assert_eq!(out, [0x55; 8]);
        state(|s| {
            assert_eq!(s.mixed, [0xa5; 3]);
            assert!(s.serial.contains("unavailable initial_bytes=3B"));
            assert!(!s.serial.contains("ready queue_size="));
            assert_eq!(s.freed(), 9);
        });
    }
}
