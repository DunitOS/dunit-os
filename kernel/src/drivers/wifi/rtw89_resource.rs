//! Read-only RTL8852BE PCI configuration preflight. Does not size, map,
//! claim or enable a BAR. The PCI transport owner must independently
//! validate an aperture and establish quiescent ownership before MMIO.
//!
//! RTL8852BE BAR2 and exact aliases: Linux v6.15 rtw89/pci.c, rtw8852be.c.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Error {
    WrongDevice,
    ConfigurationUnavailable,
    MemoryDecodeDisabled,
    InheritedMaster,
    PowerUnknown,
    NotD0,
    InvalidBar2,
    Unstable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct AssignedBar {
    pub(super) base: u64,
    pub(super) wide: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Candidate {
    pub(super) vendor: u16,
    pub(super) device: u16,
    pub(super) class: u16,
    pub(super) header_type: u8,
    pub(super) bar2: AssignedBar,
}

/// Inspect the exact scanner-selected PCI function using only configuration
/// reads and the existing PCI subsystem's read_assigned_memory_bar(2).
/// Assigned address is not proof of extent, ownership, or a usable device.
pub(super) fn inspect(
    expected_vendor: u16,
    expected_device: u16,
    mut read: impl FnMut(u8) -> u32,
    mut assigned_bar2: impl FnMut() -> Option<AssignedBar>,
) -> Result<Candidate, Error> {
    if expected_vendor != 0x10ec || !matches!(expected_device, 0xb852 | 0xb85b) {
        return Err(Error::WrongDevice);
    }
    let identity = read(0);
    let class_revision = read(8);
    let header = read(12);
    let command = read(4);
    if [identity, class_revision, header, command].contains(&u32::MAX) {
        return Err(Error::ConfigurationUnavailable);
    }
    let class = (class_revision >> 16) as u16;
    let header_type = (header >> 16) as u8;
    if identity as u16 != expected_vendor || (identity >> 16) as u16 != expected_device
        || class != 0x0280 || header_type & 0x7f != 0
    {
        return Err(Error::WrongDevice);
    }
    if command & (1 << 2) != 0 {
        return Err(Error::InheritedMaster);
    }
    if command & (1 << 1) == 0 {
        return Err(Error::MemoryDecodeDisabled);
    }

    // PCI status bit 4 advertises the standard capability list. Require a
    // complete, bounded, unambiguous PM capability; never force D0.
    if command & (1 << 20) == 0 {
        return Err(Error::PowerUnknown);
    }
    let cap_ptr = read(0x34);
    if cap_ptr == u32::MAX {
        return Err(Error::PowerUnknown);
    }
    let mut offset = cap_ptr as u8;
    let mut seen = 0u64;
    let mut pm = None;
    while offset != 0 {
        if offset < 0x40 || offset & 3 != 0 {
            return Err(Error::PowerUnknown);
        }
        let bit = 1u64 << (offset / 4);
        if seen & bit != 0 {
            return Err(Error::PowerUnknown);
        }
        seen |= bit;
        let capability = read(offset);
        if capability == u32::MAX {
            return Err(Error::PowerUnknown);
        }
        let next = (capability >> 8) as u8;
        if capability as u8 == 1 {
            if pm.is_some() || offset > 0xf8 || next == offset + 4
                || seen & (1u64 << ((offset + 4) / 4)) != 0
            {
                return Err(Error::PowerUnknown);
            }
            // The PMCSR is part of the PM capability, not another header.
            seen |= 1u64 << ((offset + 4) / 4);
            let status = read(offset + 4);
            if status == u32::MAX {
                return Err(Error::PowerUnknown);
            }
            if status & 3 != 0 {
                return Err(Error::NotD0);
            }
            pm = Some((offset, capability, status));
        }
        offset = next;
    }
    let (pm_offset, pm_cap, pm_status) = pm.ok_or(Error::PowerUnknown)?;
    let bar2 = assigned_bar2().ok_or(Error::InvalidBar2)?;
    // The address is only an assignment witness, not a measured resource span.
    if bar2.base < 0x10_0000 || bar2.base & 0xfff != 0 || bar2.base >= 1u64 << 52
        || (!bar2.wide && bar2.base >= 1u64 << 32)
    {
        return Err(Error::InvalidBar2);
    }
    // A changed identity, command, PMCSR or BAR while sampling invalidates
    // this preflight; none of these reads establish a hardware-owner lock.
    if read(0) != identity || read(8) != class_revision || read(12) != header
        || read(4) != command || read(0x34) != cap_ptr || read(pm_offset) != pm_cap
        || read(pm_offset + 4) != pm_status || assigned_bar2() != Some(bar2)
    {
        return Err(Error::Unstable);
    }
    Ok(Candidate { vendor: expected_vendor, device: expected_device, class, header_type, bar2 })
}
