//! Include the production USB modules with hardware access unavailable.

#![allow(dead_code)]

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
        pub struct Pmm;

        impl Pmm {
            pub fn alloc_frame(&self) -> Option<PhysicalAddress> {
                panic!("host tests cannot allocate DMA frames");
            }
        }

        pub fn get_pmm() -> Option<Pmm> {
            panic!("host tests cannot access the physical allocator");
        }
    }

    pub mod vmm {
        pub fn map_mmio_region(_: usize, _: usize) -> Option<usize> {
            panic!("host tests cannot map device MMIO");
        }

        pub fn unmap_mmio_region(_: usize, _: usize) -> bool {
            panic!("host tests cannot unmap device MMIO");
        }

        pub fn phys_to_virt(_: usize) -> usize {
            panic!("host tests cannot translate physical addresses");
        }
    }
}

mod drivers {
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

        pub fn enable_mmio_bus_master(_: PciDevice) {
            panic!("host tests cannot enable bus mastering");
        }
    }

    pub mod keyboard {
        pub fn push_usb_scancodes(_: &[(u8, bool)]) {
            panic!("host tests cannot post keyboard input");
        }
    }
}
