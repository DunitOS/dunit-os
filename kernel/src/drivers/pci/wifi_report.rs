//! Read-only identity of one already-cached type-0 wireless PCI function.
//! No enumeration, BAR probing, PCI configuration data writes, or MMIO.
use super::PciDevice;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct WirelessIdentity {
    pub vendor: u16,
    pub device: u16,
    pub subvendor: u16,
    pub subdevice: u16,
    pub revision: u8,
}

pub(crate) fn is_wireless_function(dev: PciDevice) -> bool {
    (dev.class_code, dev.subclass) == (0x02, 0x80) && dev.header_type & 0x7f == 0
}

/// The caller holds the existing PCI address/data lock. Only these four
/// fixed dwords may be read, at most twice each. Revalidate cached identity
/// and header before the subsystem read, then require a consistent second
/// observation; an absent or changed function never gets an exact-ID row.
pub(super) fn read_identity(dev: PciDevice, mut read: impl FnMut(u8) -> u32) -> Option<WirelessIdentity> {
    if !is_wireless_function(dev) || dev.device >= 32 || dev.function >= 8
        || dev.vendor_id == u16::MAX || dev.device_id == u16::MAX
    {
        return None;
    }
    let id = u32::from(dev.vendor_id) | (u32::from(dev.device_id) << 16);
    if read(0x00) != id { return None; }
    let class_revision = read(0x08);
    let class = (u32::from(dev.class_code) << 24) | (u32::from(dev.subclass) << 16)
        | (u32::from(dev.prog_if) << 8);
    if class_revision & !0xff != class { return None; }
    let header = read(0x0c);
    if ((header >> 16) as u8) != dev.header_type { return None; }
    let subsystem = read(0x2c);
    if subsystem == u32::MAX { return None; }
    if read(0x00) != id || read(0x08) != class_revision
        || ((read(0x0c) >> 16) as u8) != dev.header_type
        || read(0x2c) != subsystem
    {
        return None;
    }
    Some(WirelessIdentity {
        vendor: dev.vendor_id, device: dev.device_id,
        subvendor: subsystem as u16, subdevice: (subsystem >> 16) as u16,
        revision: class_revision as u8,
    })
}
