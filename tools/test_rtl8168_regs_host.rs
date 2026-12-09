//! Exercise the production RTL8168H registers against a PCI and MMIO fixture.

#[path = "../kernel/src/drivers/net/rtl8168_regs.rs"]
mod rtl8168_regs;

use drivers::pci::{PciCapabilities, PciDevice};
use rtl8168_regs::{probe, Registers};
use std::cell::{RefCell, UnsafeCell};
use std::ptr::{read_volatile, write_volatile};

const PAGE_SIZE: usize = 4096;
const BAR: u64 = 0x100000;
const ORIGINAL_COMMAND: u16 = 0x0006;
const BUS_MASTER: u16 = 1 << 2;
const INTX_DISABLED: u16 = 1 << 10;
const MAC: [u8; 6] = [0x52, 0x54, 0x12, 0x34, 0xab, 0xcd];
const RX_RING: u64 = 0x1000;
const TX_RING: u64 = 0x2000;

#[derive(Debug)]
enum StartError {
    Device,
    NoMemory,
    Quarantined,
}

struct Fixture {
    mmio: Box<UnsafeCell<[u32; PAGE_SIZE / 4]>>,
    pci_command: u16,
    link_control: u32,
    pending_transaction: bool,
    reset_stuck: bool,
    stop_request_replayed: bool,
    phy_stuck: bool,
    phy_response: u32,
    phy_registers: [u16; 32],
    time_ns: u64,
}

impl Fixture {
    fn new() -> Self {
        let mut fixture = Self {
            mmio: Box::new(UnsafeCell::new([0; PAGE_SIZE / 4])),
            pci_command: ORIGINAL_COMMAND,
            link_control: 0xc000_0103,
            pending_transaction: false,
            reset_stuck: false,
            stop_request_replayed: false,
            phy_stuck: false,
            phy_response: 0,
            phy_registers: [0; 32],
            time_ns: 0,
        };
        fixture.write(0x00, u32::from_le_bytes(MAC[..4].try_into().unwrap()));
        fixture.write(0x04, u32::from(u16::from_le_bytes([MAC[4], MAC[5]])));
        fixture.write(0x40, 0x5410_0000u32);
        fixture.write(0x53, 0x80u8);
        fixture.write(0x54, 0x02u8);
        fixture.write(0x56, 0x01u8);
        fixture.write(0x6c, 0x02u8);
        fixture.phy_registers[0] = 0x4c00; // Loopback, power-down and isolate.
        fixture.phy_registers[0x0e] = 0xffff;
        fixture.phy_registers[0x1f] = 0x0a42;
        fixture
    }

    fn base(&self) -> usize {
        self.mmio.get() as usize
    }

    // The fixture and production accessors use the same aligned byte offsets.
    fn read<T: Copy>(&self, offset: usize) -> T {
        unsafe { read_volatile((self.base() + offset) as *const T) }
    }

    fn write<T: Copy>(&mut self, offset: usize, value: T) {
        unsafe { write_volatile((self.base() + offset) as *mut T, value) }
    }

    fn tick(&mut self) -> u64 {
        match self.read::<u8>(0x37) {
            0x10 if !self.reset_stuck => self.write(0x37, 0u8),
            0x80 => self.stop_request_replayed = true,
            _ => {}
        }

        // A fresh PHYAR request appears before the driver starts its wait.
        // Leave the response latched until the driver posts another command.
        let request = self.read::<u32>(0x60);
        if request != self.phy_response && !self.phy_stuck {
            let register = (request >> 16) as usize & 0x1f;
            let busy = 1 << 31;
            self.phy_response = if request & busy == 0 {
                busy | request | u32::from(self.phy_registers[register])
            } else {
                let value = request as u16;
                self.phy_registers[register] = if register == 0 {
                    value & !(1 << 15) // Complete the standard BMCR reset.
                } else {
                    value
                };
                request & !busy
            };
            self.write(0x60, self.phy_response);
        }

        self.time_ns += 25_000;
        self.time_ns
    }
}

thread_local! {
    static DEVICE: RefCell<Fixture> = RefCell::new(Fixture::new());
}

fn with_device<T>(operation: impl FnOnce(&mut Fixture) -> T) -> T {
    DEVICE.with(|device| operation(&mut device.borrow_mut()))
}

mod clock {
    pub const TICKS_PER_SECOND: u64 = 100;

    pub fn is_high_resolution() -> bool {
        true
    }

    pub fn monotonic_ns() -> u64 {
        super::with_device(super::Fixture::tick)
    }
}

mod drivers {
    pub mod pci {
        use crate::{with_device, BAR, BUS_MASTER, PAGE_SIZE};

        #[derive(Clone, Copy)]
        pub struct PciCapabilities {
            pub first_pointer: u8,
        }

        #[derive(Clone, Copy)]
        pub struct PciDevice {
            pub bus: u8,
            pub device: u8,
            pub function: u8,
            pub vendor_id: u16,
            pub device_id: u16,
            pub class_code: u8,
            pub subclass: u8,
            pub prog_if: u8,
            pub capabilities: PciCapabilities,
        }

        #[allow(dead_code)]
        pub enum PciBar {
            None,
            Memory32(u32),
            Memory64(u64),
        }

        pub struct PciBarInfo {
            pub bar: PciBar,
            pub size: u64,
        }

        pub fn command(_: PciDevice) -> u16 {
            with_device(|device| device.pci_command)
        }

        pub fn set_command(_: PciDevice, value: u16) {
            with_device(|device| device.pci_command = value);
        }

        pub fn read_bar_info(_: PciDevice, index: u8) -> PciBarInfo {
            assert_eq!(index, 2);
            with_device(|device| assert_eq!(device.pci_command & BUS_MASTER, 0));
            PciBarInfo {
                bar: PciBar::Memory64(BAR),
                size: PAGE_SIZE as u64,
            }
        }

        pub fn message_interrupts_disabled(_: PciDevice) -> bool {
            true
        }

        pub fn read_config(_: u8, _: u8, _: u8, offset: u8) -> u32 {
            with_device(|device| match offset {
                0x40 => 0x6010, // PCIe capability followed by power management.
                0x48 => u32::from(device.pending_transaction) << 21,
                0x50 => device.link_control,
                0x60 => 1,
                0x64 => 0, // D0.
                _ => u32::MAX,
            })
        }

        pub fn write_config(_: u8, _: u8, _: u8, offset: u8, value: u32) {
            assert_eq!(offset, 0x50);
            assert_eq!(value >> 16, 0); // Leave W1C Link Status bits intact.
            with_device(|device| {
                device.link_control = (device.link_control & 0xffff_0000) | value;
            });
        }
    }
}

mod memory {
    pub mod vmm {
        use crate::{with_device, BAR, PAGE_SIZE};

        pub fn map_mmio_region(physical: usize, size: usize) -> Option<usize> {
            assert_eq!(physical as u64, BAR);
            assert_eq!(size, PAGE_SIZE);
            Some(with_device(|device| device.base()))
        }

        pub fn unmap_mmio_region(base: usize, size: usize) -> bool {
            with_device(|device| assert_eq!(base, device.base()));
            assert_eq!(size, PAGE_SIZE);
            true
        }
    }
}

fn device() -> PciDevice {
    PciDevice {
        bus: 0,
        device: 1,
        function: 0,
        vendor_id: 0x10ec,
        device_id: 0x8168,
        class_code: 2,
        subclass: 0,
        prog_if: 0,
        capabilities: PciCapabilities {
            first_pointer: 0x40,
        },
    }
}

fn active_registers() -> Registers {
    let registers = Registers::open(device()).unwrap();
    assert!(registers.reset());
    assert!(registers.initialize(MAC, RX_RING, TX_RING, 2048));
    assert!(registers.bus_master(true));
    assert!(registers.enable());
    with_device(|device| {
        let tx_config = device.read::<u32>(0x40);
        device.write(0x40, tx_config | (1 << 11)); // TX descriptor queue empty.
        device.write(0xd3, 0x30u8); // TX and RX FIFO empty.
    });
    registers
}

#[test]
fn probe_requires_the_exact_xid() {
    with_device(|device| device.write(0x40, 0x5400_0000u32));
    assert_eq!(probe(device()), None);
    with_device(|device| {
        assert_eq!(device.pci_command, ORIGINAL_COMMAND & !BUS_MASTER);
        device.write(0x40, 0x5410_0000u32);
    });
    assert_eq!(probe(device()), Some((MAC, true)));
    with_device(|device| {
        assert_eq!(device.pci_command, ORIGINAL_COMMAND & !BUS_MASTER);
    });
}

#[test]
fn configures_phy_and_rings_before_enabling_dma() {
    let registers = Registers::open(device()).unwrap();
    assert!(registers.reset());
    assert!(registers.initialize(MAC, RX_RING, TX_RING, 2048));
    assert!(!registers.enable());
    with_device(|device| {
        assert_eq!(device.link_control, 0xc000_0000);
        assert_eq!(device.pci_command & BUS_MASTER, 0);
        assert_eq!(device.read::<u8>(0x37), 0);
        assert_eq!(device.read::<u32>(0xe4), RX_RING as u32);
        assert_eq!(device.read::<u32>(0xe8), 0);
        assert_eq!(device.read::<u32>(0x20), TX_RING as u32);
        assert_eq!(device.read::<u32>(0x24), 0);
        assert_eq!(device.phy_registers[0x1f], 0);
        assert_eq!(device.phy_registers[0x0e], 0);
        assert_eq!(device.phy_registers[4], 0x01e1);
        assert_eq!(device.phy_registers[9], 0x0200);
        assert_eq!(device.phy_registers[0], 0x1200);
    });
    assert!(registers.bus_master(true));
    assert!(registers.enable());
    registers.notify_tx();
    assert_eq!(registers.mac(), Some(MAC));
    assert!(registers.link_up());
    with_device(|device| {
        assert_eq!(device.read::<u8>(0x37), 0x0c);
        assert_eq!(device.read::<u8>(0x38), 0x40);
        device.write(0x3e, u16::MAX);
    });
    assert_eq!(registers.interrupt_status(), None);
    with_device(|device| {
        let tx_config = device.read::<u32>(0x40);
        device.write(0x40, tx_config | (1 << 11));
        device.write(0x3e, 0u16);
        device.write(0xd3, 0x30u8);
    });
    assert!(registers.reset());
}

#[test]
fn rejects_ring_addresses_outside_32_bit_dma() {
    let registers = Registers::open(device()).unwrap();
    assert!(registers.reset());
    assert!(!registers.initialize(MAC, 1 << 32, TX_RING, 2048));
    assert!(!registers.initialize(MAC, RX_RING, 1 << 32, 2048));
    with_device(|device| {
        assert_eq!(device.read::<u32>(0xe4), 0);
        assert_eq!(device.read::<u32>(0xe8), 0);
        assert_eq!(device.read::<u32>(0x20), 0);
        assert_eq!(device.read::<u32>(0x24), 0);
        assert_eq!(device.pci_command & BUS_MASTER, 0);
    });
}

#[test]
fn leaves_dma_disabled_when_phy_access_times_out() {
    let registers = Registers::open(device()).unwrap();
    assert!(registers.reset());
    with_device(|device| device.phy_stuck = true);
    assert!(!registers.initialize(MAC, RX_RING, TX_RING, 2048));
    with_device(|device| {
        assert_eq!(device.pci_command & BUS_MASTER, 0);
        assert_eq!(device.read::<u8>(0x37), 0);
        assert_eq!(device.read::<u32>(0xe4), 0);
        assert_eq!(device.read::<u32>(0x20), 0);
    });
}

#[test]
fn stops_without_replaying_an_inherited_stop_request() {
    let registers = active_registers();
    with_device(|device| device.write(0x37, 0x8cu8));
    assert!(registers.reset());
    drop(registers);
    with_device(|device| {
        assert!(!device.stop_request_replayed);
        assert_eq!(device.read::<u8>(0x37), 0);
        assert_eq!(device.read::<u16>(0x3c), 0);
        assert_eq!(
            device.pci_command,
            (ORIGINAL_COMMAND & !BUS_MASTER) | INTX_DISABLED
        );
    });
}

#[test]
fn disables_bus_master_when_reset_does_not_complete() {
    let registers = active_registers();
    with_device(|device| device.reset_stuck = true);
    assert!(!registers.reset());
    with_device(|device| {
        assert_eq!(device.pci_command & BUS_MASTER, 0);
        assert_eq!(device.read::<u8>(0x37), 0x10);
    });
}

#[test]
fn requires_pcie_transactions_to_finish_after_reset() {
    let registers = active_registers();
    with_device(|device| device.pending_transaction = true);
    assert!(!registers.reset());
    with_device(|device| {
        assert_eq!(device.pci_command & BUS_MASTER, 0);
        assert_eq!(device.read::<u8>(0x37), 0);
    });
}
