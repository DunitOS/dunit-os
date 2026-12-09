#![allow(dead_code)]

extern crate alloc;

// This standalone test crate substitutes only the volatile device accesses.
extern crate self as core;
pub use std::{hint, mem, str};

#[path = "../kernel/src/drivers/i2c/acpi_hid.rs"]
mod acpi_hid;
#[path = "../kernel/src/drivers/i2c/designware.rs"]
mod designware;
#[path = "../kernel/src/drivers/i2c/hid_desc.rs"]
mod hid_desc;

use acpi_hid::{AmdController, ControllerBinding};
use designware::{discover_controllers, DesignWareController, I2cError};
use hid_desc::MAX_INPUT_REPORT_BYTES;

const BDF: (u8, u8, u8) = (0, 21, 1);
const BAR: u64 = 0xfedc_2000;
const PAGE_BYTES: usize = 4096;

fn delay_us_approx(_: u64) {
    panic!("mock controller is already in D0");
}

pub mod ptr {
    use crate::memory::vmm;

    pub unsafe fn read_volatile(address: *const u32) -> u32 {
        vmm::read(address as usize)
    }

    pub unsafe fn write_volatile(address: *mut u32, value: u32) {
        vmm::write(address as usize, value);
    }
}

mod drivers {
    pub mod pci {
        use std::cell::Cell;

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
            pub capabilities: PciCapabilities,
        }

        #[derive(Clone, Copy, PartialEq, Eq)]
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

        thread_local! {
            pub static COMMAND: Cell<u16> = const { Cell::new(0) };
            pub static BAR_PROBES: Cell<usize> = const { Cell::new(0) };
            pub static DEVICE_ID: Cell<u16> = const { Cell::new(0x9de9) };
        }

        pub fn scan(mut visit: impl FnMut(PciDevice)) {
            let (bus, device, function) = crate::BDF;
            let i2c = PciDevice {
                bus,
                device,
                function,
                vendor_id: 0x8086,
                device_id: DEVICE_ID.with(Cell::get),
                class_code: 0x0c,
                subclass: 0x80,
                capabilities: PciCapabilities { first_pointer: 0 },
            };
            visit(i2c);
            visit(PciDevice {
                function: 2,
                device_id: 0x9daa,
                ..i2c
            });
        }

        pub fn read_bar_decoded(_: PciDevice, index: u8) -> PciBar {
            assert_eq!(index, 0);
            PciBar::Memory64(crate::BAR)
        }

        pub fn read_bar_info(dev: PciDevice, index: u8) -> PciBarInfo {
            BAR_PROBES.with(|count| count.set(count.get() + 1));
            PciBarInfo {
                bar: read_bar_decoded(dev, index),
                size: crate::PAGE_BYTES as u64,
            }
        }

        pub fn command(_: PciDevice) -> u16 {
            COMMAND.with(Cell::get)
        }

        pub fn set_command(_: PciDevice, command: u16) {
            COMMAND.with(|value| value.set(command));
        }

        pub fn read_config(_: u8, _: u8, _: u8, _: u8) -> u32 {
            panic!("mock controller has no capabilities list");
        }

        pub fn write_config(_: u8, _: u8, _: u8, _: u8, _: u32) {
            panic!("mock controller has no capabilities list");
        }
    }
}

mod memory {
    pub mod vmm {
        use std::cell::{Cell, RefCell};
        use std::collections::VecDeque;

        const VIRT_BASE: usize = 0x3000;
        const DATA_CMD: usize = 0x10;
        const RAW_INTR_STAT: usize = 0x34;
        const CLR_INTR: usize = 0x40;
        const ENABLE: usize = 0x6c;
        const STATUS: usize = 0x70;
        const ENABLE_STATUS: usize = 0x9c;
        const READ: u32 = 1 << 8;
        const STOP: u32 = 1 << 9;

        struct MockMmio {
            words: [u32; crate::PAGE_BYTES / 4],
            input: VecDeque<u8>,
            rx_fifo: VecDeque<u8>,
            commands: Vec<u32>,
        }

        thread_local! {
            static MMIO: RefCell<Option<MockMmio>> = const { RefCell::new(None) };
            pub static LPSS_CAPS: Cell<u32> = const { Cell::new(0) };
            pub static LPSS_ACCESSIBLE: Cell<bool> = const { Cell::new(true) };
            pub static BUS_ACTIVE: Cell<bool> = const { Cell::new(false) };
            pub static COMPONENT: Cell<u32> = const { Cell::new(0x4457_0140) };
            pub static MMIO_WRITES: Cell<usize> = const { Cell::new(0) };
        }

        fn with_mmio<T>(access: impl FnOnce(&mut MockMmio) -> T) -> T {
            MMIO.with(|state| access(state.borrow_mut().as_mut().expect("unmapped MMIO")))
        }

        pub fn map_mmio_region(phys: usize, length: usize) -> Option<usize> {
            assert_eq!((phys as u64, length), (crate::BAR, crate::PAGE_BYTES));
            let mut words = [0; crate::PAGE_BYTES / 4];
            // A slow firmware count is preserved, while a short count must be raised.
            words[0x14 / 4] = 1;
            words[0x18 / 4] = 1300;
            words[0x0fc / 4] = COMPONENT.with(Cell::get);
            words[0x0f4 / 4] = (2 << 16) | (3 << 8);
            words[0x200 / 4] = 0x1234_0002;
            words[0x204 / 4] = 4;
            words[0x2fc / 4] = LPSS_CAPS.with(Cell::get);
            MMIO.with(|state| {
                *state.borrow_mut() = Some(MockMmio {
                    words,
                    input: VecDeque::new(),
                    rx_fifo: VecDeque::new(),
                    commands: Vec::new(),
                });
            });
            Some(VIRT_BASE)
        }

        pub fn unmap_mmio_region(virt: usize, length: usize) -> bool {
            assert_eq!((virt, length), (VIRT_BASE, crate::PAGE_BYTES));
            MMIO.with(|state| state.borrow_mut().take().is_some())
        }

        pub fn read(address: usize) -> u32 {
            let offset = address - VIRT_BASE;
            assert!(offset < 0x100 || LPSS_ACCESSIBLE.with(Cell::get));
            with_mmio(|mmio| match offset {
                DATA_CMD => u32::from(mmio.rx_fifo.pop_front().expect("empty RX FIFO")),
                CLR_INTR => std::mem::take(&mut mmio.words[RAW_INTR_STAT / 4]),
                STATUS => {
                    0x06 | u32::from(BUS_ACTIVE.with(Cell::get))
                        | (u32::from(!mmio.rx_fifo.is_empty()) << 3)
                }
                ENABLE_STATUS => mmio.words[ENABLE / 4] & 1,
                _ => mmio.words[offset / 4],
            })
        }

        pub fn write(address: usize, value: u32) {
            let offset = address - VIRT_BASE;
            assert!(offset < 0x100 || LPSS_ACCESSIBLE.with(Cell::get));
            MMIO_WRITES.with(|count| count.set(count.get() + 1));
            with_mmio(|mmio| {
                mmio.words[offset / 4] = value;
                if offset == DATA_CMD {
                    mmio.commands.push(value);
                    if value & READ != 0 {
                        mmio.rx_fifo
                            .push_back(mmio.input.pop_front().expect("input exhausted"));
                    }
                    if value & STOP != 0 {
                        mmio.words[RAW_INTR_STAT / 4] |= 1 << 9;
                    }
                }
            });
        }

        pub fn begin_input(bytes: &[u8]) {
            with_mmio(|mmio| {
                mmio.input = bytes.iter().copied().collect();
                mmio.commands.clear();
            });
        }

        pub fn assert_commands(expected: &[u32]) {
            with_mmio(|mmio| {
                assert_eq!(mmio.commands, expected);
                assert!(mmio.input.is_empty());
                assert!(mmio.rx_fifo.is_empty());
            });
        }

        pub fn reg(offset: usize) -> u32 {
            read(VIRT_BASE + offset)
        }
    }
}

use drivers::pci::{BAR_PROBES, COMMAND, DEVICE_ID};
use memory::vmm::{
    assert_commands, begin_input, reg, BUS_ACTIVE, COMPONENT, LPSS_ACCESSIBLE, LPSS_CAPS,
    MMIO_WRITES,
};

fn controller() -> DesignWareController {
    discover_controllers(&[ControllerBinding::Pci(BDF)])
        .pop()
        .expect("bound controller")
}

#[test]
fn only_probes_a_bound_supported_controller() {
    BAR_PROBES.with(|value| value.set(0));
    COMMAND.with(|value| value.set(0));
    assert!(discover_controllers(&[
        ControllerBinding::Pci((0, 21, 0)),
        ControllerBinding::Pci((0, 21, 2))
    ])
    .is_empty());
    BAR_PROBES.with(|value| assert_eq!(value.get(), 0));
    COMMAND.with(|value| assert_eq!(value.get(), 0));
    let ctrl = controller();
    assert_eq!(ctrl.binding, ControllerBinding::Pci(BDF));
    assert_eq!((ctrl.tx_fifo_depth, ctrl.rx_fifo_depth), (3, 4));
    BAR_PROBES.with(|value| assert_eq!(value.get(), 1));
    COMMAND.with(|value| assert_eq!(value.get(), 1 << 1));
}

#[test]
fn unsupported_lpss_type_restores_pci_command() {
    LPSS_CAPS.with(|caps| caps.set(0x20));
    COMMAND.with(|value| value.set(1));
    assert!(discover_controllers(&[ControllerBinding::Pci(BDF)]).is_empty());
    COMMAND.with(|value| assert_eq!(value.get(), 1));
}

#[test]
fn uses_fixed_clock_and_conservative_timings_for_each_intel_generation() {
    for (id, clock_mhz, sda_hold) in [
        (0x02e8, 216, 50),
        (0x9de9, 216, 50),
        (0xa0e8, 120, 28),
        (0x51e8, 133, 6),
        (0x7e78, 133, 6),
        (0x7778, 133, 6),
    ] {
        DEVICE_ID.with(|device| device.set(id));
        assert_eq!(controller().pci_id, Some((0x8086, id)));
        assert_eq!(reg(0x14), clock_mhz * 5);
        assert_eq!(reg(0x18), 1300);
        assert_eq!(reg(0x1c), clock_mhz);
        assert_eq!(reg(0x20), (clock_mhz * 16).div_ceil(10));
        assert_eq!(reg(0x7c), sda_hold);
        assert_eq!(reg(0x200), 0x1234_0002);
        assert_eq!(reg(0x204), 7);
    }
}

fn amd_binding(kind: AmdController, length: u32) -> ControllerBinding {
    ControllerBinding::AmdMmio {
        kind,
        base: BAR,
        length,
    }
}

#[test]
fn amd_uses_its_apd_clock_without_accessing_lpss() {
    LPSS_ACCESSIBLE.with(|value| value.set(false));
    for (kind, clock_mhz) in [
        (AmdController::Amd0010, 133),
        (AmdController::Amdi0010, 150),
    ] {
        let binding = amd_binding(kind, PAGE_BYTES as u32);
        let mut controllers = discover_controllers(&[binding, binding]);
        assert_eq!(controllers.len(), 1);
        let mut controller = controllers.pop().unwrap();
        assert_eq!(controller.binding, binding);
        assert_eq!(controller.pci_id, None);
        assert_eq!(reg(0x14), clock_mhz * 5);
        assert_eq!(reg(0x1c), clock_mhz);
        assert_eq!(reg(0x7c), 0);
        controller.set_speed(400_000).unwrap();
        begin_input(&[4, 0, 3, 5]);
        let mut report = [0; 4];
        assert_eq!(controller.read_hid_report(0x2c, &mut report), Ok(Some(4)));
        assert_eq!(report, [4, 0, 3, 5]);
    }
}

#[test]
fn rejects_short_unrecognized_or_busy_amd_mmio_without_register_writes() {
    LPSS_ACCESSIBLE.with(|value| value.set(false));
    assert!(discover_controllers(&[amd_binding(AmdController::Amdi0010, 128)]).is_empty());
    let binding = amd_binding(AmdController::Amdi0010, PAGE_BYTES as u32);
    COMPONENT.with(|value| value.set(u32::MAX));
    assert!(discover_controllers(&[binding]).is_empty());
    COMPONENT.with(|value| value.set(0x4457_0140));
    BUS_ACTIVE.with(|value| value.set(true));
    assert!(discover_controllers(&[binding]).is_empty());
    MMIO_WRITES.with(|count| assert_eq!(count.get(), 0));
}

#[test]
fn reads_full_hid_capacity_with_one_stop() {
    let mut ctrl = controller();
    let mut report = [0x5a; MAX_INPUT_REPORT_BYTES];
    report[..2].copy_from_slice(&5u16.to_le_bytes());
    begin_input(&report);
    let mut buf = [0; MAX_INPUT_REPORT_BYTES];
    assert_eq!(ctrl.read_hid_report(0x2c, &mut buf), Ok(Some(5)));
    assert_eq!(buf, report);
    let mut commands = [0x100; MAX_INPUT_REPORT_BYTES];
    commands[MAX_INPUT_REPORT_BYTES - 1] = 0x300;
    assert_commands(&commands);
}

#[test]
fn distinguishes_reset_idle_and_invalid_input_lengths() {
    let mut ctrl = controller();
    for (length, expected) in [
        (0u16, Ok(Some(0))),
        (1, Err(I2cError::InvalidReport)),
        (2, Ok(None)),
        (3, Ok(Some(3))),
        (4, Ok(Some(4))),
        (5, Err(I2cError::InvalidReport)),
        (0xffff, Ok(None)),
    ] {
        let [lo, hi] = length.to_le_bytes();
        begin_input(&[lo, hi, 0xaa, 0xbb]);
        let mut buf = [0; 4];
        assert_eq!(ctrl.read_hid_report(0x2c, &mut buf), expected);
        assert_commands(&[0x100, 0x100, 0x100, 0x300]);
    }
}

#[test]
fn starts_a_register_read_with_restart() {
    let mut ctrl = controller();
    begin_input(&[0x12, 0x34]);
    let mut buf = [0; 2];
    assert_eq!(ctrl.write_read(0x2c, &[0x05, 0x00], &mut buf), Ok(()));
    assert_eq!(buf, [0x12, 0x34]);
    assert_commands(&[0x05, 0x00, 0x500, 0x300]);
}

#[test]
fn uses_conservative_speed_modes() {
    let mut ctrl = controller();
    assert_eq!(reg(0) & 0x06, 2);
    assert_eq!(ctrl.set_speed(399_999), Ok(()));
    assert_eq!(reg(0) & 0x06, 2);
    assert_eq!(ctrl.set_speed(400_000), Ok(()));
    assert_eq!(reg(0) & 0x06, 4);
    assert_eq!(ctrl.set_speed(99_999), Err(I2cError::InvalidArgs));
    assert_eq!(reg(0) & 0x06, 4);
    assert_eq!(ctrl.set_speed(100_000), Ok(()));
    assert_eq!(reg(0) & 0x06, 2);
    assert!(reg(0x14) + reg(0x18) >= 1200);
    assert!(reg(0x1c) + reg(0x20) >= 300);
}
