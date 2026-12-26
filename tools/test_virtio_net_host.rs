//! Exercise the production legacy VirtIO-net descriptors and DMA lifetime.

#[allow(dead_code)]
#[path = "../kernel/src/drivers/virtio_split_ring.rs"]
mod virtio_split_ring;
#[path = "../kernel/src/drivers/dma.rs"]
mod dma;
#[path = "../kernel/src/drivers/net/receive.rs"]
mod receive;
#[allow(dead_code)]
#[path = "../kernel/src/drivers/net/rings.rs"]
mod rings;
#[path = "../kernel/src/drivers/net/virtio_net.rs"]
mod virtio_net;

use drivers::pci::{PciCapabilities, PciDevice};
use packet::{Hardware, StartError};
use std::cell::RefCell;
use std::ptr::{read_volatile, write_volatile};
use virtio_net::{probe, Controller};

const BASE: u16 = 0xc100;
const ORIGINAL_COMMAND: u16 = 0x0007;
const MAC: [u8; 6] = [0x52, 0x54, 0, 0x12, 0x34, 0x56];
const MAC_AND_STATUS: u32 = (1 << 5) | (1 << 16);
const QUEUE_SIZE: u16 = 16;
const PAGE_SIZE: usize = 4096;

mod packet {
    use super::rings::{Counters, Error};

    #[derive(Debug)]
    pub enum StartError {
        NoMemory,
        Device,
        Quarantined,
    }

    pub trait Hardware {
        fn mac(&self) -> [u8; 6];
        fn link_up(&mut self) -> bool;
        fn failed(&self) -> bool;
        fn counters(&self) -> &Counters;
        fn rx_drops(&self) -> u64;
        fn tx_errors(&self) -> u64;
        fn tx_ready(&self) -> bool;
        fn rx_frame(&self, index: usize) -> Option<&[u8]>;
        fn consume_rx(&mut self, count: usize);
        fn submit_packet(&mut self, frame: &[u8]) -> Result<(), Error>;
        fn poll(&mut self);
        fn stop(&mut self) -> bool;
    }
}

struct Allocation {
    physical: usize,
    words: Box<[u64]>,
    freed: usize,
}

impl Allocation {
    fn contains(&self, physical: usize) -> bool {
        (self.physical..self.physical + self.words.len() * 8).contains(&physical)
    }
}

struct Fixture {
    command: u16,
    status: u8,
    queue: usize,
    pfns: [u32; 2],
    features: u32,
    reset_stuck: bool,
    clock_ns: u64,
    allocations: Vec<Allocation>,
}

impl Fixture {
    const fn new() -> Self {
        Self {
            command: ORIGINAL_COMMAND,
            status: 0,
            queue: 0,
            pfns: [0; 2],
            features: 0,
            reset_stuck: false,
            clock_ns: 0,
            allocations: Vec::new(),
        }
    }

    fn queue_address(&mut self, index: usize) -> usize {
        self.virtual_address(self.pfns[index] as usize * PAGE_SIZE)
    }

    fn virtual_address(&mut self, physical: usize) -> usize {
        let allocation = self
            .allocations
            .iter_mut()
            .find(|a| a.contains(physical))
            .unwrap();
        allocation.words.as_mut_ptr() as usize + (physical - allocation.physical)
    }
}

thread_local! {
    static DEVICE: RefCell<Fixture> = const { RefCell::new(Fixture::new()) };
}

fn with_device<T>(operation: impl FnOnce(&mut Fixture) -> T) -> T {
    DEVICE.with(|state| operation(&mut state.borrow_mut()))
}

mod drivers {
    pub mod pci {
        use crate::{with_device, BASE};

        #[derive(Clone, Copy)]
        pub struct PciCapabilities {
            pub first_pointer: u8,
        }

        #[derive(Clone, Copy)]
        pub struct PciDevice {
            pub vendor_id: u16,
            pub device_id: u16,
            pub class_code: u8,
            pub subclass: u8,
            pub bus: u8,
            pub device: u8,
            pub function: u8,
            pub capabilities: PciCapabilities,
        }

        pub enum PciBar {
            Io(u32),
            Unassigned,
        }

        pub struct PciBarInfo {
            pub bar: PciBar,
            pub size: u64,
        }

        pub fn command(_: PciDevice) -> u16 {
            with_device(|state| state.command)
        }

        pub fn set_command(_: PciDevice, command: u16) {
            with_device(|state| {
                if command & 4 != 0 {
                    assert!(state.pfns.iter().all(|&pfn| pfn != 0));
                }
                state.command = command;
            });
        }

        pub fn read_config(_: u8, _: u8, _: u8, offset: u8) -> u32 {
            match offset {
                0x08 => 0,
                0x40 => (1 << 31) | 0x11,
                _ => panic!("unexpected PCI configuration read {offset:#x}"),
            }
        }

        pub fn read_bar_info(_: PciDevice, index: u8) -> PciBarInfo {
            assert_eq!(with_device(|state| state.command) & 4, 0);
            let bar = if index == 0 {
                PciBar::Io(u32::from(BASE))
            } else {
                PciBar::Unassigned
            };
            PciBarInfo { bar, size: 32 }
        }
    }
}

mod hal {
    use crate::{with_device, BASE, MAC, MAC_AND_STATUS, QUEUE_SIZE};

    pub unsafe fn hal_inb(port: u16) -> u8 {
        match port - BASE {
            18 => with_device(|state| state.status),
            19 => 0,
            offset @ 20..=25 => MAC[usize::from(offset - 20)],
            _ => panic!("unexpected input byte {port:#x}"),
        }
    }

    pub unsafe fn hal_inw(port: u16) -> u16 {
        match port - BASE {
            12 => QUEUE_SIZE,
            26 => 1,
            _ => panic!("unexpected input word {port:#x}"),
        }
    }

    pub unsafe fn hal_inl(port: u16) -> u32 {
        match port - BASE {
            0 => MAC_AND_STATUS | (1 << 15) | (1 << 27),
            8 => with_device(|state| state.pfns[state.queue]),
            _ => panic!("unexpected input dword {port:#x}"),
        }
    }

    pub unsafe fn hal_outb(port: u16, status: u8) {
        assert_eq!(port - BASE, 18);
        with_device(|state| {
            if status == 0 {
                if state.reset_stuck {
                    return;
                }
                state.pfns.fill(0);
            }
            state.status = status;
        });
    }

    pub unsafe fn hal_outw(port: u16, value: u16) {
        match port - BASE {
            14 => with_device(|state| state.queue = usize::from(value)),
            16 => with_device(|state| {
                assert!(value < 2);
                assert_ne!(state.command & 4, 0);
                assert_eq!(state.status, 7);
            }),
            _ => panic!("unexpected output word {port:#x}"),
        }
    }

    pub unsafe fn hal_outl(port: u16, value: u32) {
        with_device(|state| match port - BASE {
            4 => state.features = value,
            8 => {
                assert_eq!(state.command & 4, 0);
                state.pfns[state.queue] = value;
            }
            _ => panic!("unexpected output dword {port:#x}"),
        });
    }
}

mod clock {
    use crate::with_device;

    pub fn monotonic_ns() -> u64 {
        with_device(|state| {
            state.clock_ns += 10_000;
            state.clock_ns
        })
    }
}

mod memory {
    pub mod pmm {
        use crate::{with_device, Allocation, PAGE_SIZE};

        pub struct PhysicalAddress(pub usize);
        pub struct Pmm;

        pub fn get_pmm() -> Option<&'static Pmm> {
            Some(&Pmm)
        }

        impl PhysicalAddress {
            pub fn as_usize(&self) -> usize {
                self.0
            }
        }

        impl Pmm {
            pub fn alloc_contiguous_below(
                &self,
                pages: usize,
                limit: usize,
            ) -> Option<PhysicalAddress> {
                with_device(|state| {
                    let physical = state.allocations.len() * 0x100000 + PAGE_SIZE;
                    assert!(physical + pages * PAGE_SIZE <= limit);
                    state.allocations.push(Allocation {
                        physical,
                        words: vec![0; pages * (PAGE_SIZE / 8)].into_boxed_slice(),
                        freed: 0,
                    });
                    Some(PhysicalAddress(physical))
                })
            }

            pub fn free_frame(&self, address: PhysicalAddress) {
                with_device(|state| {
                    let index = state
                        .allocations
                        .iter()
                        .position(|a| a.contains(address.0))
                        .unwrap();
                    if index < 2 {
                        assert_eq!(state.command & 4, 0);
                        assert_eq!(state.status, 0);
                    }
                    let allocation = &mut state.allocations[index];
                    allocation.freed += 1;
                    assert!(allocation.freed <= allocation.words.len() * 8 / PAGE_SIZE);
                });
            }
        }
    }

    pub mod vmm {
        use crate::with_device;

        pub fn phys_to_virt(address: usize) -> usize {
            with_device(|state| state.virtual_address(address))
        }
    }
}

fn device() -> PciDevice {
    with_device(|state| *state = Fixture::new());
    PciDevice {
        vendor_id: 0x1af4,
        device_id: 0x1000,
        class_code: 2,
        subclass: 0,
        bus: 0,
        device: 3,
        function: 0,
        capabilities: PciCapabilities { first_pointer: 0 },
    }
}

unsafe fn descriptor(base: usize, index: usize) -> (usize, u32, u16, u16) {
    let entry = base + index * 16;
    (
        read_volatile(entry as *const u64) as usize,
        read_volatile((entry + 8) as *const u32),
        read_volatile((entry + 12) as *const u16),
        read_volatile((entry + 14) as *const u16),
    )
}

unsafe fn complete(base: usize, index: u16, id: u32, bytes: u32) {
    let used = base + PAGE_SIZE;
    let entry = used + 4 + usize::from(index % QUEUE_SIZE) * 8;
    write_volatile(entry as *mut u32, id);
    write_volatile((entry + 4) as *mut u32, bytes);
    write_volatile((used + 2) as *mut u16, index.wrapping_add(1));
}

#[test]
fn probe_reads_config_without_restoring_firmware_dma() {
    let mut dev = device();
    assert_eq!(probe(dev), Some((MAC, true)));
    assert_eq!(with_device(|state| state.command), ORIGINAL_COMMAND & !4);
    assert_eq!(with_device(|state| (state.pfns, state.status)), ([0; 2], 0));

    dev.capabilities.first_pointer = 0x40;
    assert_eq!(probe(dev), None);
    assert!(matches!(Controller::start(dev), Err(StartError::Device)));
    assert!(with_device(|state| state.allocations.is_empty()));
}

#[test]
fn legacy_header_and_payload_use_separate_descriptors_in_both_directions() {
    let mut driver = Controller::start(device()).unwrap();
    assert_eq!(driver.mac(), MAC);
    assert!(driver.link_up());
    assert_eq!(with_device(|state| state.features), MAC_AND_STATUS);

    let frame = [0x42; 60];
    let rx = with_device(|state| state.queue_address(0));
    let (_, length, flags, next) = unsafe { descriptor(rx, 0) };
    assert_eq!((length, flags, next), (10, 3, 1));
    let (payload, length, flags, _) = unsafe { descriptor(rx, 1) };
    assert_eq!((length, flags), (1514, 2));
    unsafe {
        let address = memory::vmm::phys_to_virt(payload) as *mut u8;
        std::ptr::copy_nonoverlapping(frame.as_ptr(), address, 42);
        complete(rx, 0, 0, 52);
    }
    driver.poll();
    let received = driver.rx_frame(0).unwrap();
    assert_eq!(&received[..42], &frame[..42]);
    assert_eq!(&received[42..], &[0; 18]);
    assert_eq!(driver.rx_drops(), 0);
    driver.consume_rx(1);
    assert_eq!(driver.rx_frame(0), None);

    for _ in 0..QUEUE_SIZE / 2 {
        driver.submit_packet(&frame).unwrap();
    }
    assert!(!driver.tx_ready());
    assert_eq!(driver.submit_packet(&frame), Err(rings::Error::Full));
    assert_eq!(driver.tx_errors(), 1);
    let tx = with_device(|state| state.queue_address(1));
    let (header, length, flags, next) = unsafe { descriptor(tx, 0) };
    assert_eq!((length, flags, next), (10, 1, 1));
    let (payload, length, flags, _) = unsafe { descriptor(tx, 1) };
    assert_eq!((length, flags), (60, 0));
    unsafe {
        let header = memory::vmm::phys_to_virt(header) as *const u8;
        let payload = memory::vmm::phys_to_virt(payload) as *const u8;
        assert_eq!(std::slice::from_raw_parts(header, 10), &[0; 10]);
        assert_eq!(std::slice::from_raw_parts(payload, 60), &frame);
        complete(tx, 0, 0, 0);
    }
    driver.poll();
    assert!(driver.tx_ready());
    assert_eq!(driver.counters().tx_completed, 1);
    assert!(driver.stop());
    drop(driver);
    assert!(with_device(|state| state
        .allocations
        .iter()
        .all(|a| a.freed == a.words.len() * 8 / PAGE_SIZE)));
}

#[test]
fn duplicate_rx_completion_does_not_repost_the_buffer() {
    let mut driver = Controller::start(device()).unwrap();
    let rx = with_device(|state| state.queue_address(0));
    let avail_index = (rx + usize::from(QUEUE_SIZE) * 16 + 2) as *const u16;
    let initial_index = unsafe { read_volatile(avail_index) };
    unsafe {
        complete(rx, 0, 0, 70);
        complete(rx, 1, 0, 70);
    }
    driver.poll();
    assert!(driver.failed());
    assert_eq!(with_device(|state| state.command) & 4, 0);
    assert_eq!(unsafe { read_volatile(avail_index) }, initial_index);
    assert_eq!(driver.counters().rx_packets, 1);
}

#[test]
fn duplicate_tx_completion_cannot_complete_another_buffer() {
    let mut driver = Controller::start(device()).unwrap();
    for _ in 0..2 {
        driver.submit_packet(&[0x42; 60]).unwrap();
    }
    let tx = with_device(|state| state.queue_address(1));
    unsafe {
        complete(tx, 0, 0, 0);
        complete(tx, 1, 0, 0);
    }
    driver.poll();
    assert!(driver.failed());
    assert!(!driver.tx_ready());
    assert_eq!(with_device(|state| state.command) & 4, 0);
    assert_eq!(driver.counters().tx_completed, 1);
}

#[test]
fn invalid_completion_masks_dma_and_unconfirmed_reset_retains_device_memory() {
    let mut driver = Controller::start(device()).unwrap();
    let rx = with_device(|state| state.queue_address(0));
    unsafe { complete(rx, 0, 1, 70) };
    driver.poll();
    assert!(driver.failed());
    assert_eq!(with_device(|state| state.command) & 4, 0);
    assert_eq!(driver.rx_frame(0), None);

    with_device(|state| state.reset_stuck = true);
    assert!(!driver.stop());
    drop(driver);
    with_device(|state| {
        assert_eq!(state.command & 4, 0);
        assert_eq!(state.allocations[0].freed, 0);
        assert_eq!(state.allocations[1].freed, 0);
        let cpu_queue = &state.allocations[2];
        assert_eq!(cpu_queue.freed, cpu_queue.words.len() * 8 / PAGE_SIZE);
    });
}
