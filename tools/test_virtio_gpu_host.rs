//! Run the production GPU completion/lifetime tests against their existing
//! in-memory command, register and used-ring fixtures. No actual PCI or PMM.
#![allow(dead_code)]
extern crate alloc;

#[path = "../kernel/src/drivers/display/virtio_gpu.rs"]
mod virtio_gpu;
#[path = "../kernel/src/drivers/display/edid.rs"]
mod edid;
#[path = "../kernel/src/drivers/display/scanout.rs"]
mod scanout;
use memory::pmm::PhysicalAddress;
#[path = "../kernel/src/drivers/virtio_split_ring.rs"]
mod virtio_split_ring;

#[derive(Clone, Copy)]
struct Mode {
    width: u32,
    height: u32,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum DisplayError {
    Unsupported,
    InvalidMode,
    Io,
    AccessDenied,
    Unavailable,
    DeviceLost,
}
#[derive(Default)]
struct SharedPins {
    retained: bool,
    retired: scanout::RetiredPins,
}
#[derive(Clone, Copy)]
struct Framebuffer {
    address: usize,
    width: u32,
    height: u32,
    pitch: u32,
}
fn serial_write(_: &str) {}
mod serial {
    pub fn write_dec(_: u64) {}
}

mod drivers {
    pub mod pci {
        #[derive(Clone, Copy)]
        pub struct PciDevice {
            pub bus: u8,
            pub device: u8,
            pub function: u8,
            pub vendor_id: u16,
            pub device_id: u16,
        }
        pub enum PciBar {
            None,
            Io(u32),
            Memory32(u32),
            Memory64(u64),
        }
        pub struct PciBarInfo {
            pub bar: PciBar,
            pub size: u64,
        }
        pub fn for_each_device(_: impl FnMut(PciDevice)) {
            panic!("unexpected PCI enumeration");
        }
        pub fn enable_mmio_bus_master(_: PciDevice) {
            panic!("unexpected PCI ownership");
        }
        pub fn read_config(_: u8, _: u8, _: u8, _: u8) -> u32 {
            panic!("unexpected PCI read");
        }
        pub fn read_bar_info(_: PciDevice, _: u8) -> PciBarInfo {
            panic!("unexpected BAR probe");
        }
    }
}

mod memory {
    pub mod pmm {
        #[derive(Clone, Copy)]
        pub struct PhysicalAddress(usize);
        impl PhysicalAddress {
            pub fn as_usize(self) -> usize {
                self.0
            }
            pub fn from_usize(v: usize) -> Self {
                Self(v)
            }
        }
        pub struct Pmm;
        impl Pmm {
            pub fn alloc_contiguous(&self, _: usize) -> Option<PhysicalAddress> {
                panic!("unexpected allocation");
            }
            pub fn free_frame(&self, _: PhysicalAddress) {
                panic!("unexpected physical free");
            }
        }
        pub fn get_pmm() -> Option<&'static Pmm> {
            panic!("unexpected PMM request");
        }
    }
    pub mod vmm {
        pub fn phys_to_virt(_: usize) -> usize {
            panic!("unexpected mapping");
        }
        pub fn map_mmio_region(_: usize, _: usize) -> Option<usize> {
            panic!("unexpected device mapping");
        }
        pub fn unmap_mmio_region(_: usize, _: usize) -> bool {
            panic!("unexpected device unmapping");
        }
    }
}
