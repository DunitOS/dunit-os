//! Include the production USB modules with hardware access unavailable.

#![allow(dead_code)]
extern crate alloc;

#[path = "../kernel/src/drivers/dma.rs"]
pub(crate) mod dma;

#[path = "../kernel/src/drivers/usb/mod.rs"]
mod usb;

mod sync {
    use std::sync::{Mutex, MutexGuard};

    pub struct SpinLock<T>(Mutex<T>);

    impl<T> SpinLock<T> {
        pub const fn new(value: T) -> Self {
            Self(Mutex::new(value))
        }

        pub fn lock(&self) -> MutexGuard<'_, T> {
            self.0.lock().unwrap()
        }

        pub fn try_lock(&self) -> Option<MutexGuard<'_, T>> {
            self.0.try_lock().ok()
        }
    }
}

fn serial_write(_: &str) {}

mod serial {
    pub fn write_hex(_: u64, _: usize) {}
    pub fn write_dec(_: u64) {}
}

mod input {
    pub fn set_mouse_relative_source(_: bool) {
        panic!("host tests cannot set a hardware input source");
    }

    pub fn push_mouse_relative(_: i32, _: i32, _: u8, _: i32) {
        panic!("host tests cannot post hardware input");
    }

    pub fn push_mouse_absolute(_: i32, _: i32, _: u8, _: i32) {
        panic!("host tests cannot post hardware input");
    }

    pub fn mouse_bounds() -> (i32, i32) {
        panic!("host tests cannot query hardware input");
    }
}

mod memory {
    pub mod pmm {
        pub struct PhysicalAddress(pub usize);
        impl PhysicalAddress {
            pub fn as_usize(self) -> usize {
                self.0
            }
        }
        pub struct Pmm;

        impl Pmm {
            pub fn alloc_frame(&self) -> Option<PhysicalAddress> {
                panic!("host tests cannot allocate DMA frames");
            }
            pub fn alloc_contiguous_below(&self, n: usize, end: usize) -> Option<PhysicalAddress> {
                crate::test_dma::allocate(n, end).map(PhysicalAddress)
            }
            pub fn free_frame(&self, a: PhysicalAddress) {
                crate::test_dma::free(a.0);
            }
        }

        static PMM: Pmm = Pmm;
        pub fn get_pmm() -> Option<&'static Pmm> {
            assert!(crate::test_dma::enabled(), "unexpected PMM access");
            Some(&PMM)
        }
    }

    pub mod vmm {
        pub fn map_mmio_region(_: usize, _: usize) -> Option<usize> {
            panic!("host tests cannot map device MMIO");
        }

        pub fn unmap_mmio_region(_: usize, _: usize) -> bool {
            panic!("host tests cannot unmap device MMIO");
        }

        pub fn phys_to_virt(p: usize) -> usize {
            crate::test_dma::address(p)
        }
    }
}

mod drivers {
    pub(crate) use crate::dma;
    pub mod registry {
        pub enum DeviceClass {
            UsbController,
        }

        pub fn register(_: &str, _: DeviceClass, _: &str) {
            panic!("host tests cannot register hardware");
        }
    }

    pub mod pci {
        #[derive(Clone, Copy)]
        pub struct PciDevice {
            pub class_code: u8,
            pub header_type: u8,
            pub subclass: u8,
            pub prog_if: u8,
            pub vendor_id: u16,
            pub device_id: u16,
            pub bus: u8,
            pub device: u8,
            pub function: u8,
        }

        pub enum PciBar {
            Memory64(u64),
            Memory32(u32),
            Io(u32),
            None,
        }

        pub fn read_bar(_: u8, _: u8, _: u8, _: u8) -> u32 {
            panic!("host tests cannot read PCI registers");
        }

        pub fn read_bar_decoded(_: PciDevice, _: u8) -> PciBar {
            panic!("host tests cannot read PCI registers");
        }

        pub fn scan(_: impl FnMut(PciDevice)) {
            panic!("host tests cannot scan PCI");
        }

        pub struct PciBarInfo {
            pub bar: PciBar,
            pub size: u64,
        }
        pub fn read_bar_info(_: PciDevice, _: u8) -> PciBarInfo {
            panic!("unexpected BAR probe");
        }
        pub fn command(_: PciDevice) -> u16 {
            panic!("unexpected PCI read");
        }
        pub fn set_command(_: PciDevice, _: u16) {
            panic!("unexpected PCI write");
        }
        pub fn message_interrupts_disabled(_: PciDevice) -> bool {
            panic!("unexpected PCI read");
        }
    }

    pub mod keyboard {
        pub fn push_usb_scancodes(_: &[(u8, bool)]) {
            panic!("host tests cannot post keyboard input");
        }
    }
}

// Run the production arena against owned ordinary host pages. Hardware access
// remains unavailable; only explicit tests below opt in.
const PAGE_SIZE: usize = 4096;
struct DmaPage {
    phys: u64,
    virt: usize,
}
enum XhciError {
    DmaAlloc,
}
#[path = "../kernel/src/drivers/usb/xhci/dma_owner.rs"]
mod arena;
mod test_dma {
    use std::cell::RefCell;
    struct Page {
        phys: usize,
        data: Box<[u64; 512]>,
        freed: bool,
    }
    struct State {
        pages: Vec<Page>,
        limit: usize,
    }
    thread_local! {static STATE:RefCell<Option<State>>=const{RefCell::new(None)};}
    pub fn enabled() -> bool {
        STATE.with(|s| s.borrow().is_some())
    }
    pub fn start(limit: usize) {
        STATE.with(|s| {
            *s.borrow_mut() = Some(State {
                pages: vec![],
                limit,
            })
        });
    }
    pub fn allocate(n: usize, end: usize) -> Option<usize> {
        assert_eq!(n, 1);
        STATE.with(|s| {
            let mut s = s.borrow_mut();
            let s = s.as_mut().expect("unexpected DMA allocation");
            if s.pages.len() >= s.limit {
                return None;
            }
            let phys = 0x100000 + s.pages.len() * 4096;
            if phys + 4096 > end {
                return None;
            }
            s.pages.push(Page {
                phys,
                data: Box::new([0u64; 512]),
                freed: false,
            });
            Some(phys)
        })
    }
    pub fn address(p: usize) -> usize {
        STATE.with(|s| {
            let mut s = s.borrow_mut();
            let s = s.as_mut().expect("unexpected translation");
            let page = s.pages.iter_mut().find(|x| x.phys == p).unwrap();
            assert!(!page.freed);
            page.data.as_mut_ptr() as usize
        })
    }
    pub fn free(p: usize) {
        STATE.with(|s| {
            let mut s = s.borrow_mut();
            let s = s.as_mut().expect("unexpected free");
            let page = s.pages.iter_mut().find(|x| x.phys == p).unwrap();
            assert!(!page.freed);
            page.freed = true;
        });
    }
    pub fn freed() -> usize {
        STATE.with(|s| {
            s.borrow()
                .as_ref()
                .unwrap()
                .pages
                .iter()
                .filter(|p| p.freed)
                .count()
        })
    }
}

#[test]
fn xhci_arena_unpublished_failure_reclaims_exactly_owned_pages() {
    test_dma::start(2);
    let mut a = arena::Arena::new();
    assert!(a.allocate().is_ok());
    assert!(a.allocate().is_ok());
    assert!(a.allocate().is_err());
    assert_eq!(a.count(), 2);
    drop(a);
    assert_eq!(test_dma::freed(), 2);
}
#[test]
fn xhci_arena_tracks_pages_added_after_publish_and_quarantines_all() {
    test_dma::start(4);
    let mut a = arena::Arena::new();
    assert!(a.allocate().is_ok());
    a.publish();
    assert!(a.allocate().is_ok());
    assert_eq!(a.count(), 2);
    drop(a);
    assert_eq!(test_dma::freed(), 0);
}
#[test]
fn xhci_arena_confirmed_stop_retires_each_page_once() {
    test_dma::start(4);
    let mut a = arena::Arena::new();
    assert!(a.allocate().is_ok());
    a.publish();
    assert!(a.allocate().is_ok());
    // CPU fixture has no device, so the positive retirement precondition is true.
    unsafe {
        a.retire_after_stop();
    }
    assert_eq!(a.count(), 0);
    assert_eq!(test_dma::freed(), 2);
    drop(a);
    assert_eq!(test_dma::freed(), 2);
}
