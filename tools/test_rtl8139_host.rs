//! Exercise the production RTL8139 backend against a register and DMA fixture.

#[path = "../kernel/src/drivers/dma.rs"]
mod dma;
#[path = "../kernel/src/drivers/net/receive.rs"]
mod receive;
#[path = "../kernel/src/drivers/net/rtl8139.rs"]
mod rtl8139;

use packet::{Hardware, StartError};
use std::cell::RefCell;

const BASE: u16 = 0xc000;
const DMA_BASE: u32 = 0x100000;
const RING_BYTES: usize = 32768;

mod rings {
    #[derive(Debug, PartialEq, Eq)]
    pub enum Error {
        InvalidLength,
        Full,
        Completion,
    }

    #[derive(Default)]
    pub struct Counters {
        pub tx_packets: u64,
        pub tx_bytes: u64,
        pub tx_completed: u64,
        pub tx_full: u64,
        pub rx_packets: u64,
        pub rx_bytes: u64,
        pub rx_dropped: u64,
    }
}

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
    pages_freed: usize,
}

struct Fixture {
    registers: [u8; 256],
    pci_command: u16,
    bar_size: u64,
    allocations: Vec<Allocation>,
    io_writes: usize,
    reset_stuck: bool,
    second_reset_stuck: bool,
    reset_attempts: usize,
    bar_probes: usize,
    command_writes: usize,
    master_enables: usize,
    msi_enabled: bool,
    failed_bar_probe: bool,
    failed_master_off: bool,
    ignore_intx: bool,
    bad_publish: bool,
    stuck_clear: bool,
    failed_release: bool,
    time_ns: u64,
}

impl Fixture {
    fn new() -> Self {
        let mut registers = [0; 256];
        registers[..6].copy_from_slice(&[0x52, 0x54, 0, 0x12, 0x34, 0x56]);
        registers[0x40..0x44].copy_from_slice(&0x7480_0000u32.to_le_bytes());
        let mut fixture = Self {
            registers,
            pci_command: 5,
            bar_size: 256,
            allocations: Vec::new(),
            io_writes: 0,
            reset_stuck: false, second_reset_stuck: false,
            reset_attempts: 0, bar_probes: 0, command_writes: 0, master_enables: 0,
            msi_enabled: false, failed_bar_probe: false, failed_master_off: false,
            ignore_intx: false, bad_publish: false, stuck_clear: false, failed_release: false,
            time_ns: 0,
        };
        fixture.reset();
        fixture
    }

    fn reset(&mut self) {
        self.registers[0x37] = 0;
        self.registers[0x38..0x3a].copy_from_slice(&0xfff0u16.to_le_bytes());
        self.registers[0x3a..0x40].fill(0);
        // QEMU reset clears RX and C+ ring, not the four legacy TxAddr values.
        self.registers[0x30..0x34].fill(0);
        self.registers[0xe0..0xec].fill(0);
        for slot in 0..4 {
            let status = 0x10 + slot * 4;
            self.registers[status..status + 4].copy_from_slice(&0x2000u32.to_le_bytes());
        }
    }

    fn addresses_clear(&self) -> bool {
        self.registers[0x20..0x34].iter().all(|&b| b==0)
            && self.registers[0xe4..0xec].iter().all(|&b| b==0)
    }
    fn command(&self) -> u8 {
        let read = u16::from_le_bytes(self.registers[0x38..0x3a].try_into().unwrap());
        let write = u16::from_le_bytes(self.registers[0x3a..0x3c].try_into().unwrap());
        self.registers[0x37]
            | u8::from(read.wrapping_add(16) as usize % RING_BYTES == write as usize)
    }

    fn push(&mut self, bytes: &[u8]) {
        let address = u32::from_le_bytes(self.registers[0x30..0x34].try_into().unwrap());
        assert_eq!(address, DMA_BASE);
        assert_ne!(self.pci_command & 4, 0);
        let write = u16::from_le_bytes(self.registers[0x3a..0x3c].try_into().unwrap()) as usize;
        let ring = self.allocations[0].words.as_mut_ptr().cast::<u8>();
        for (index, &byte) in bytes.iter().enumerate() {
            unsafe { ring.add((write + index) % RING_BYTES).write(byte) };
        }
        let next = (write + bytes.len()).next_multiple_of(4) % RING_BYTES;
        self.registers[0x3a..0x3c].copy_from_slice(&(next as u16).to_le_bytes());
        self.registers[0x3e] |= 1;
    }

    fn push_frame(&mut self, frame: &[u8]) {
        let header = ((frame.len() as u32 + 4) << 16) | 1;
        let record = [header.to_le_bytes().as_slice(), frame, &[0xaa; 4]].concat();
        self.push(&record);
    }
}

thread_local! {
    static DEVICE: RefCell<Fixture> = RefCell::new(Fixture::new());
}

fn with_device<T>(operation: impl FnOnce(&mut Fixture) -> T) -> T {
    DEVICE.with(|device| operation(&mut device.borrow_mut()))
}

mod drivers {
    pub mod pci {
        use crate::{with_device, BASE};

        #[derive(Clone, Copy)]
        pub struct PciDevice {
            pub vendor_id: u16,
            pub device_id: u16,
            pub class_code: u8,
            pub subclass: u8,
            pub prog_if: u8,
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
            with_device(|device| device.pci_command)
        }

        pub fn message_interrupts_disabled(_: PciDevice) -> bool {
            with_device(|device| !device.msi_enabled)
        }
        pub fn set_command_checked(_: PciDevice, command: u16) -> bool {
            with_device(|device| {
                device.command_writes += 1;
                if device.failed_master_off && device.master_enables != 0 && command & 4 == 0 {
                    return false;
                }
                if device.failed_release && device.master_enables != 0 && device.addresses_clear()
                    && command & 4 == 0 && command & 1 != 0 {
                    // Fault only after addresses were actually cleared: safe
                    // retreat cannot assume command restoration succeeded.
                    device.pci_command = command & !1;
                    return false;
                }
                if command & 4 != 0 && device.pci_command & 4 == 0 {
                    assert!(!device.addresses_clear(), "BME before real pointers");
                    device.master_enables += 1;
                }
                device.pci_command = if device.ignore_intx { command & !0x400 } else { command };
                device.pci_command == command
            })
        }
        pub fn read_assigned_io_bar(_: PciDevice, index: u8) -> Option<u32> {
            (index == 0).then_some(u32::from(BASE))
        }
        pub fn probe_quiesced_io_bar(_: PciDevice, index: u8, expected: u32) -> Option<PciBarInfo> {
            with_device(|device| {
                device.bar_probes += 1;
                assert_eq!(device.pci_command & 4, 0);
                assert!(device.reset_attempts > 0);
                assert_eq!(device.registers[0x37]&0x1c,0);
                assert_eq!(index,0); assert_eq!(expected,u32::from(BASE));
                if device.failed_bar_probe {
                    device.pci_command &= !3; // uncertain restore, decode remains off
                    None
                } else {
                    Some(PciBarInfo { bar: PciBar::Io(u32::from(BASE)), size: device.bar_size })
                }
            })
        }
    }
}

mod memory {
    pub mod pmm {
        use crate::{with_device, Allocation, DMA_BASE};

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
                with_device(|device| {
                    let physical = DMA_BASE as usize + device.allocations.len() * 0x100000;
                    assert!(physical + pages * 4096 <= limit);
                    device.allocations.push(Allocation {
                        physical,
                        words: vec![0; pages * 512].into_boxed_slice(),
                        pages_freed: 0,
                    });
                    Some(PhysicalAddress(physical))
                })
            }

            pub fn free_frame(&self, address: PhysicalAddress) {
                with_device(|device| {
                    let addresses_clear = device.addresses_clear();
                    for allocation in &mut device.allocations {
                        if (allocation.physical..allocation.physical + allocation.words.len() * 8)
                            .contains(&address.0)
                        {
                            if allocation.physical == DMA_BASE as usize {
                                assert_eq!(device.pci_command & 4, 0);
                                assert!(!device.reset_stuck);
                                assert!(addresses_clear, "published DMA freed with stale hardware addresses");
                            }
                            allocation.pages_freed += 1;
                            return;
                        }
                    }
                    panic!("release of an unallocated page");
                });
            }
        }
    }

    pub mod vmm {
        use crate::with_device;

        pub fn phys_to_virt(address: usize) -> usize {
            with_device(|device| {
                let allocation = device
                    .allocations
                    .iter_mut()
                    .find(|entry| entry.physical == address)
                    .unwrap();
                allocation.words.as_mut_ptr() as usize
            })
        }
    }
}

mod hal {
    use crate::{with_device, BASE};

    pub unsafe fn hal_inb(port: u16) -> u8 {
        with_device(|device| {
            assert_ne!(device.pci_command & 1, 0);
            let offset = (port - BASE) as usize;
            if offset == 0x37 {
                device.command()
            } else {
                device.registers[offset]
            }
        })
    }

    fn read<const N: usize>(port: u16) -> [u8; N] {
        with_device(|device| {
            assert_ne!(device.pci_command & 1, 0);
            let start = (port - BASE) as usize;
            device.registers[start..start + N].try_into().unwrap()
        })
    }

    pub unsafe fn hal_inw(port: u16) -> u16 {
        u16::from_le_bytes(read(port))
    }
    pub unsafe fn hal_inl(port: u16) -> u32 {
        u32::from_le_bytes(read(port))
    }

    fn write(port: u16, bytes: &[u8]) {
        with_device(|device| {
            assert_ne!(device.pci_command & 1, 0);
            device.io_writes += 1;
            let offset = (port - BASE) as usize;
            if offset == 0x37 && bytes == [0x10] {
                device.reset_attempts += 1;
                if device.reset_stuck || (device.second_reset_stuck && device.reset_attempts >= 2) {
                    device.reset_stuck = true;
                    device.registers[offset]=0x10;
                } else { device.reset(); }
            } else if offset == 0x20 && bytes.len()==4
                && ((device.bad_publish && bytes != [0;4])
                    || (device.stuck_clear && device.master_enables != 0 && bytes == [0;4])) {
                // Device ignores an address write in either private fault case.
            } else if offset == 0x3e {
                for (byte, mask) in device.registers[offset..offset + bytes.len()]
                    .iter_mut()
                    .zip(bytes)
                {
                    *byte &= !mask;
                }
            } else {
                device.registers[offset..offset + bytes.len()].copy_from_slice(bytes);
            }
        });
    }

    pub unsafe fn hal_outb(port: u16, value: u8) {
        write(port, &[value]);
    }
    pub unsafe fn hal_outw(port: u16, value: u16) {
        write(port, &value.to_le_bytes());
    }
    pub unsafe fn hal_outl(port: u16, value: u32) {
        write(port, &value.to_le_bytes());
    }
}

mod clock {
    use crate::with_device;

    pub fn monotonic_ns() -> u64 {
        with_device(|device| {
            device.time_ns += 1_000_000;
            device.time_ns
        })
    }
}

fn device() -> drivers::pci::PciDevice {
    drivers::pci::PciDevice {
        vendor_id: 0x10ec,
        device_id: 0x8139,
        class_code: 2,
        subclass: 0,
        prog_if: 0,
    }
}

#[test]
fn probe_is_read_only_aperture_then_owner_requires_full_bar_after_reset() {
    let expected = ([0x52, 0x54, 0, 0x12, 0x34, 0x56], true);
    assert_eq!(rtl8139::probe(device()), Some(expected));
    with_device(|state| {
        assert_eq!(state.pci_command, 1);
        assert!(state.allocations.is_empty());
        assert_eq!(state.io_writes, 0);
        assert_eq!(state.reset_attempts, 0);
        assert_eq!(state.bar_probes, 0);
        state.bar_size = 128;
    });
    assert!(matches!(
        rtl8139::Controller::start(device()),
        Err(StartError::Device)
    ));
    with_device(|state| {
        assert_eq!(state.reset_attempts,1); assert_eq!(state.bar_probes,1);
        assert!(state.allocations.is_empty());
    });
}

#[test]
fn receives_wrapped_payload_without_the_fcs_and_reclaims_after_reset() {
    let mut controller = rtl8139::Controller::start(device()).unwrap();
    assert_eq!(controller.mac(), [0x52, 0x54, 0, 0x12, 0x34, 0x56]);
    assert!(controller.link_up());
    for fill in 0..21u8 {
        let frame = [fill; 1514];
        with_device(|state| state.push_frame(&frame));
        controller.poll();
        assert_eq!(controller.rx_frame(0), Some(frame.as_slice()));
        controller.consume_rx(1);
    }
    let frame: Vec<u8> = (0..1024).map(|i| (i % 251) as u8).collect();
    with_device(|state| state.push_frame(&frame));
    controller.poll();
    assert_eq!(controller.rx_frame(0), Some(frame.as_slice()));
    assert_eq!(controller.counters().rx_packets, 22);
    assert_eq!(controller.rx_drops(), 0);
    assert!(controller.stop());
    drop(controller);
    with_device(|state| {
        assert_eq!(
            state.allocations[0].pages_freed,
            state.allocations[0].words.len() / 512
        )
    });
}

#[test]
fn transmitter_respects_all_four_dma_owners() {
    let mut controller = rtl8139::Controller::start(device()).unwrap();
    for fill in 1..=4u8 {
        assert!(controller.tx_ready());
        controller.submit_packet(&[fill; 60]).unwrap();
    }
    assert!(!controller.tx_ready());
    assert_eq!(controller.submit_packet(&[0; 60]), Err(rings::Error::Full));
    with_device(|state| {
        let memory = state.allocations[0].words.as_ptr().cast::<u8>();
        for slot in 0..4 {
            let start = 0x20 + slot * 4;
            let address = u32::from_le_bytes(state.registers[start..start + 4].try_into().unwrap());
            let frame = unsafe {
                std::slice::from_raw_parts(memory.add((address - DMA_BASE) as usize), 60)
            };
            assert_eq!(frame, &[slot as u8 + 1; 60]);
        }
        state.registers[0x10..0x14].copy_from_slice(&0xa000u32.to_le_bytes());
    });
    controller.poll();
    assert!(controller.tx_ready());
    controller.submit_packet(&[7; 60]).unwrap();
    assert_eq!(controller.counters().tx_packets, 5);
    assert_eq!(controller.counters().tx_completed, 1);
    assert_eq!(controller.tx_errors(), 1);
}

#[test]
fn malformed_ring_and_unconfirmed_reset_keep_dma_reserved() {
    let mut controller = rtl8139::Controller::start(device()).unwrap();
    with_device(|state| state.push(&0xffff_0001u32.to_le_bytes()));
    controller.poll();
    assert!(controller.failed());
    assert!(controller.rx_frame(0).is_none());
    with_device(|state| {
        assert_eq!(state.pci_command & 4, 0);
        state.reset_stuck = true;
    });
    assert!(!controller.stop());
    drop(controller);
    with_device(|state| {
        assert_eq!(state.pci_command & 4, 0);
        assert_eq!(state.allocations[0].pages_freed, 0);
        assert_ne!(state.allocations[1].pages_freed, 0);
    });
}

#[test]
fn short_write_reaps_multiple_completions_and_makes_tx_writable() {
    let mut controller = rtl8139::Controller::start(device()).unwrap();
    for _ in 0..4 {
        controller.submit_packet(&[0; 60]).unwrap();
    }
    assert!(!controller.tx_ready());
    with_device(|state| {
        for slot in 0..2 {
            let status = 0x10 + slot * 4;
            state.registers[status..status + 4].copy_from_slice(&0xa000u32.to_le_bytes());
        }
    });
    assert!(!controller.tx_ready());
    controller.submit_packet(&[1; 60]).unwrap();
    assert!(controller.tx_ready());
    assert_eq!(controller.counters().tx_completed, 2);
}


fn serial_write(_: &str) {}

#[test]
fn firmware_message_irq_and_uncertain_bar_never_admit_dma() {
    with_device(|state| state.msi_enabled=true);
    assert!(matches!(rtl8139::Controller::start(device()),Err(StartError::Device)));
    with_device(|state| {
        assert_eq!(state.command_writes,0);assert_eq!(state.io_writes,0);
        state.msi_enabled=false;state.failed_bar_probe=true;
    });
    assert!(matches!(rtl8139::Controller::start(device()),Err(StartError::Quarantined)));
    with_device(|state| {
        assert!(state.allocations.is_empty());assert_eq!(state.master_enables,0);
        assert_eq!(state.bar_probes,1);assert_eq!(state.pci_command&7,0);
    });
}

#[test]
fn ignored_pointer_publication_never_enables_dma_and_resets_before_release() {
    with_device(|state| state.bad_publish=true);
    assert!(matches!(rtl8139::Controller::start(device()),Err(StartError::Device)));
    with_device(|state| {
        assert_eq!(state.master_enables,0);assert_eq!(state.reset_attempts,2);
        assert!(state.addresses_clear());assert_eq!(state.pci_command&4,0);
        assert_eq!(state.allocations[0].pages_freed,state.allocations[0].words.len()/512);
    });
}

#[test]
fn stale_tx_pointer_after_confirmed_reset_quarantines_dma_and_never_retries() {
    let mut controller=rtl8139::Controller::start(device()).unwrap();
    with_device(|state| state.stuck_clear=true);
    assert!(!controller.stop());assert!(!controller.stop());drop(controller);
    with_device(|state| {
        assert_eq!(state.reset_attempts,2);assert!(!state.addresses_clear());
        assert_eq!(state.pci_command&7,0);assert_eq!(state.allocations[0].pages_freed,0);
        assert_ne!(state.allocations[1].pages_freed,0);
    });
}

#[test]
fn unconfirmed_master_off_or_final_restore_never_reclaims_dma() {
    let mut controller=rtl8139::Controller::start(device()).unwrap();
    with_device(|state| state.failed_master_off=true);
    assert!(!controller.stop());drop(controller);
    with_device(|state| {
        assert_eq!(state.reset_attempts,2);assert!(!state.addresses_clear());
        assert_eq!(state.allocations[0].pages_freed,0);
        *state=Fixture::new();
    });
    let mut controller=rtl8139::Controller::start(device()).unwrap();
    with_device(|state| state.failed_release=true);
    assert!(!controller.stop());drop(controller);
    with_device(|state| {
        assert_eq!(state.reset_attempts,2);assert!(state.addresses_clear());
        assert_eq!(state.pci_command&7,0);assert_eq!(state.allocations[0].pages_freed,0);
    });
}

#[test]
fn legacy_hardwired_intx_disable_is_the_only_optional_command_bit() {
    with_device(|state| state.ignore_intx=true);
    let mut controller=rtl8139::Controller::start(device()).unwrap();
    assert!(controller.stop());drop(controller);
    with_device(|state| {
        assert_eq!(state.pci_command,1);assert!(state.addresses_clear());
        assert_eq!(state.allocations[0].pages_freed,state.allocations[0].words.len()/512);
    });
}


#[test]
fn partial_address_publication_followed_by_unconfirmed_reset_keeps_dma_even_without_bme() {
    with_device(|state| {state.bad_publish=true;state.second_reset_stuck=true;});
    assert!(matches!(rtl8139::Controller::start(device()),Err(StartError::Quarantined)));
    with_device(|state| {
        assert_eq!(state.master_enables,0);
        assert_eq!(state.reset_attempts,2);
        assert!(!state.addresses_clear());
        assert_eq!(state.pci_command&7,0);
        assert_eq!(state.allocations[0].pages_freed,0,
            "pointer publication, not BME enable, is the DMA ownership boundary");
    });
}
