//! Read-only Wi-Fi identification through an enabled Intel PCI memory BAR.
//!
//! Registers follow OpenBSD iwx and Linux iwlwifi. Resolving a blank RF ID
//! requires a PRPH probe after claiming the NIC.

use crate::drivers::pci::{self, PciBar, PciDevice};
use crate::memory::vmm;

const PCI_COMMAND_MEMORY: u16 = 1 << 1;
const PCI_CAP_POWER_MANAGEMENT: u8 = 0x01;
const PCI_PMCSR_OFFSET: u8 = 4;
const PCI_PMCSR_STATE_MASK: u32 = 3;
const PCI_FIRST_CAPABILITY: u8 = 0x40;
const PCI_LAST_PM_CAPABILITY: u8 = 0xf8;
const CSR_PAGE_BYTES: usize = 4096;
const CSR_HW_REV: usize = 0x028;
const CSR_HW_RF_ID: usize = 0x09c;
pub(super) const RF_TYPE_MASK: u32 = 0x00ff_f000;

#[derive(Debug, Eq, PartialEq)]
pub(super) enum ProbeError {
    PciConfigUnavailable,
    MemoryDecodingDisabled,
    PowerStateUnknown,
    PowerStateNotD0(u8),
    InvalidBar0,
    MapBar0,
    UnmapBar0,
    InvalidRevision,
}

#[derive(Debug, Eq, PartialEq)]
pub(super) struct Identity {
    pub(super) hw_revision: u32,
    pub(super) rf_id: Option<u32>,
}

pub(super) fn probe(device: PciDevice, read_rf_id: bool) -> Result<Identity, ProbeError> {
    let command = pci::command(device);
    if command == u16::MAX {
        return Err(ProbeError::PciConfigUnavailable);
    }
    if command & PCI_COMMAND_MEMORY == 0 {
        return Err(ProbeError::MemoryDecodingDisabled);
    }
    require_d0(device)?;

    // Use the assigned BAR without reprogramming its size or PCI command.
    let low = config(device, 0x10);
    if !matches!(low & 7, 0 | 4) {
        return Err(ProbeError::InvalidBar0);
    }
    let physical = match pci::read_bar_decoded(device, 0) {
        PciBar::Memory32(address) => u64::from(address),
        PciBar::Memory64(address) => address,
        PciBar::Io(_) | PciBar::None => return Err(ProbeError::InvalidBar0),
    };
    if physical < 0x10_0000
        || physical & (CSR_PAGE_BYTES as u64 - 1) != 0
        || physical
            .checked_add(CSR_PAGE_BYTES as u64)
            .is_none_or(|end| end > 1 << 52)
    {
        return Err(ProbeError::InvalidBar0);
    }

    let base =
        vmm::map_mmio_region(physical as usize, CSR_PAGE_BYTES).ok_or(ProbeError::MapBar0)?;
    let identity = read_identity(
        |offset| {
            // Both CSR offsets and their 32-bit reads lie within the mapped page.
            unsafe { core::ptr::read_volatile((base + offset) as *const u32) }
        },
        read_rf_id,
    );
    if !vmm::unmap_mmio_region(base, CSR_PAGE_BYTES) {
        return Err(ProbeError::UnmapBar0);
    }
    identity
}

pub(super) fn read_identity(
    mut read: impl FnMut(usize) -> u32,
    read_rf_id: bool,
) -> Result<Identity, ProbeError> {
    let revision = read(CSR_HW_REV);
    let rf_id = read_rf_id
        .then(|| read(CSR_HW_RF_ID))
        .filter(|&id| id != u32::MAX && id & RF_TYPE_MASK != 0 && read(CSR_HW_RF_ID) == id);
    let revision_stable = read(CSR_HW_REV) == revision;
    if revision == u32::MAX || revision & 0xfff0 == 0 || !revision_stable {
        return Err(ProbeError::InvalidRevision);
    }
    Ok(Identity {
        hw_revision: revision,
        rf_id,
    })
}

pub(super) fn require_d0(device: PciDevice) -> Result<(), ProbeError> {
    let mut offset = device.capabilities.first_pointer;
    let mut seen = 0u64;
    while offset >= PCI_FIRST_CAPABILITY && offset & 3 == 0 {
        let bit = 1u64 << (offset / 4);
        if seen & bit != 0 {
            break;
        }
        seen |= bit;
        let capability = config(device, offset);
        if capability == u32::MAX {
            break;
        }
        if capability as u8 == PCI_CAP_POWER_MANAGEMENT && offset <= PCI_LAST_PM_CAPABILITY {
            let control = config(device, offset + PCI_PMCSR_OFFSET);
            if control == u32::MAX {
                break;
            }
            let state = (control & PCI_PMCSR_STATE_MASK) as u8;
            return if state == 0 {
                Ok(())
            } else {
                Err(ProbeError::PowerStateNotD0(state))
            };
        }
        offset = (capability >> 8) as u8;
    }
    Err(ProbeError::PowerStateUnknown)
}

fn config(device: PciDevice, offset: u8) -> u32 {
    pci::read_config(device.bus, device.device, device.function, offset)
}
