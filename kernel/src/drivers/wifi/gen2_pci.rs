//! PCI ownership for the optional Intel Gen2 firmware probe.

use super::registers::{Registers, BAR_BYTES};
use crate::{
    clock::{is_high_resolution, monotonic_ns, TICKS_PER_SECOND},
    drivers::{
        pci::{self, PciBar, PciDevice},
        wifi,
    },
    memory::vmm,
};
use core::ptr::{read_volatile, write_volatile};

const PCI_MEMORY: u16 = 1 << 1;
const PCI_MASTER: u16 = 1 << 2;
const PCI_INTX_DISABLE: u16 = 1 << 10;
const COMMAND_FIELDS: u16 = PCI_MEMORY | PCI_MASTER | PCI_INTX_DISABLE;
const PCI_EXPRESS: u8 = 0x10;
const PCIE_PENDING: u32 = 1 << 21; // Device Status.Transactions Pending.
const PHYS_LIMIT: u64 = 1 << 52;
const PAGE_BYTES: u64 = 4096;
const CFG_IDLE_US: u32 = 200_000;
const SPIN_LIMIT: usize = 4_000_000;

#[derive(Debug)]
pub(super) enum Error {
    PowerState,
    MessageInterrupts,
    Config,
    Busy,
    Bar,
    Map,
}

pub(super) struct PciTransport {
    device: PciDevice,
    saved_command: u16,
    status: u8,
    base: Option<usize>,
    deadline: u64,
}

impl PciTransport {
    pub(super) fn claim(device: PciDevice) -> Result<Self, Error> {
        if !wifi::gen2_in_d0(device) {
            return Err(Error::PowerState);
        }
        if !pci::message_interrupts_disabled(device) {
            return Err(Error::MessageInterrupts);
        }
        let status = pcie_device_status(device).ok_or(Error::Config)?;
        let original = pci::command(device);
        if original == u16::MAX {
            return Err(Error::Config);
        }
        let saved_command = original & !PCI_MASTER;
        let mut device = Self {
            device,
            saved_command,
            status,
            base: None,
            deadline: 0,
        };
        if !device.set_command(saved_command | PCI_INTX_DISABLE) {
            return Err(Error::Config);
        }
        if !device.wait_pcie_idle() {
            return Err(Error::Busy);
        }

        let bar = pci::read_bar_info(device.device, 0);
        let physical = match bar.bar {
            PciBar::Memory32(address) => u64::from(address),
            PciBar::Memory64(address) => address,
            _ => return Err(Error::Bar),
        };
        if bar.size < BAR_BYTES as u64
            || physical < 0x10_0000
            || physical & (PAGE_BYTES - 1) != 0
            || physical
                .checked_add(BAR_BYTES as u64)
                .is_none_or(|end| end > PHYS_LIMIT)
        {
            return Err(Error::Bar);
        }
        device.base = Some(vmm::map_mmio_region(physical as usize, BAR_BYTES).ok_or(Error::Map)?);
        if !device.set_command(saved_command | PCI_INTX_DISABLE | PCI_MEMORY) {
            return Err(Error::Config);
        }
        Ok(device)
    }

    fn set_command(&self, requested: u16) -> bool {
        pci::set_command(self.device, requested);
        let observed = pci::command(self.device);
        observed != u16::MAX && observed & COMMAND_FIELDS == requested & COMMAND_FIELDS
    }

    pub(super) fn bus_master(&mut self, enabled: bool) -> bool {
        let command = self.saved_command | PCI_INTX_DISABLE | PCI_MEMORY;
        self.set_command(if enabled {
            command | PCI_MASTER
        } else {
            command
        })
    }

    pub(super) fn wait_pcie_idle(&mut self) -> bool {
        self.begin_phase(CFG_IDLE_US);
        loop {
            let status = config(self.device, self.status);
            if status == u32::MAX {
                return false;
            }
            if status & PCIE_PENDING == 0 {
                return true;
            }
            if !self.delay_us(20) {
                return false;
            }
        }
    }

    fn register(&self, offset: usize, width: usize) -> usize {
        assert!(offset <= BAR_BYTES - width && offset % width == 0);
        self.base.expect("claimed Wi-Fi BAR") + offset
    }
}

impl Registers for PciTransport {
    fn begin_phase(&mut self, microseconds: u32) {
        self.deadline = monotonic_ns().saturating_add(u64::from(microseconds) * 1_000);
    }

    fn phase_expired(&self) -> bool {
        monotonic_ns() >= self.deadline
    }

    fn read32(&mut self, offset: usize) -> u32 {
        unsafe { read_volatile(self.register(offset, 4) as *const u32) }
    }

    fn write32(&mut self, offset: usize, value: u32) {
        unsafe { write_volatile(self.register(offset, 4) as *mut u32, value) };
    }

    fn write8(&mut self, offset: usize, value: u8) {
        unsafe { write_volatile(self.register(offset, 1) as *mut u8, value) };
    }

    fn delay_us(&mut self, microseconds: u32) -> bool {
        let slack = if is_high_resolution() {
            0
        } else {
            1_000_000_000 / TICKS_PER_SECOND
        };
        let target = monotonic_ns().saturating_add(u64::from(microseconds) * 1_000 + slack);
        if target > self.deadline {
            return false;
        }
        for _ in 0..SPIN_LIMIT {
            if monotonic_ns() >= target {
                return true;
            }
            core::hint::spin_loop();
        }
        false
    }
}

impl Drop for PciTransport {
    fn drop(&mut self) {
        // Even an unverified stop leaves the supported PCI function with
        // mastering and legacy interrupts disabled. Published pages remain owned.
        let _ = self.set_command(self.saved_command | PCI_INTX_DISABLE);
        if let Some(base) = self.base {
            let _ = vmm::unmap_mmio_region(base, BAR_BYTES);
        }
    }
}

fn config(device: PciDevice, offset: u8) -> u32 {
    pci::read_config(device.bus, device.device, device.function, offset)
}

fn pcie_device_status(device: PciDevice) -> Option<u8> {
    let mut seen = 0u64;
    let mut offset = device.capabilities.first_pointer;
    while offset >= 0x40 && offset & 3 == 0 {
        let member = 1u64 << (offset / 4);
        if seen & member != 0 {
            break;
        }
        seen |= member;
        let cap = config(device, offset);
        if cap == u32::MAX {
            break;
        }
        if cap as u8 == PCI_EXPRESS {
            // PCIe endpoints, including RC integrated endpoints, expose
            // Device Control and Status eight bytes into the capability.
            let cap_type = (cap >> 20) & 0xf;
            if offset <= 0xf4 && matches!(cap_type, 0 | 1 | 9) {
                return Some(offset + 8);
            }
            break;
        }
        offset = (cap >> 8) as u8;
    }
    None
}
