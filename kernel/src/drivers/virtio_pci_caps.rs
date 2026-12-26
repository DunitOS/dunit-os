//! Architecture-independent, read-only VirtIO PCI capability discovery.
//! OASIS VirtIO 1.2 §4.1.4. No BAR sizing, indirect PCI_CFG access, device
//! register mapping, feature negotiation, interrupt or queue setup.
//! The optional PCI_CFG selector is recorded without reading its body/data.
pub(crate) const VENDOR: u16 = 0x1af4;
const MAX_REGIONS: usize = 48;
const CAP_VENDOR: u8 = 0x09;
const CAP_LIST: u32 = 1 << 20;
const HEADER_BAR_COUNT: usize = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Error {
    NotVirtio,
    UnsupportedHeader,
    NoCapabilities,
    Unreadable,
    InvalidPointer,
    CapabilityLoop,
    OverlappingCapability,
    InvalidLength,
    InvalidBar,
    InvalidRegion,
    InvalidNotifyMultiplier,
    MissingRequired,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BarKind {
    Io,
    Memory32,
    Memory64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Bar {
    pub kind: BarKind,
    pub base: u64,
    pub prefetch: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BarSlot {
    Register(Bar),
    HighHalf,
    Invalid,
}
fn decode_bars(raw: [u32; HEADER_BAR_COUNT]) -> [BarSlot; HEADER_BAR_COUNT] {
    let mut result = [BarSlot::Invalid; HEADER_BAR_COUNT];
    let mut n = 0;
    while n < raw.len() {
        let low = raw[n];
        if low != u32::MAX {
            if low & 1 != 0 {
                if low & 2 == 0 {
                    result[n] = BarSlot::Register(Bar {
                        kind: BarKind::Io,
                        base: u64::from(low & !3),
                        prefetch: false,
                    });
                }
            } else {
                let prefetch = low & 8 != 0;
                match (low >> 1) & 3 {
                    0 => {
                        result[n] = BarSlot::Register(Bar {
                            kind: BarKind::Memory32,
                            base: u64::from(low & !15),
                            prefetch,
                        })
                    }
                    2 if n + 1 < raw.len() => {
                        result[n] = BarSlot::Register(Bar {
                            kind: BarKind::Memory64,
                            base: (u64::from(raw[n + 1]) << 32) | u64::from(low & !15),
                            prefetch,
                        });
                        result[n + 1] = BarSlot::HighHalf;
                        n += 1;
                    }
                    _ => {}
                }
            }
        }
        n += 1;
    }
    result
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RegionKind {
    Common,
    Notify,
    Isr,
    Device,
}
impl RegionKind {
    fn from_type(kind: u8) -> Option<Self> {
        match kind {
            1 => Some(Self::Common),
            2 => Some(Self::Notify),
            3 => Some(Self::Isr),
            4 => Some(Self::Device),
            _ => None,
        }
    }
    fn minimum_bytes(self) -> u32 {
        match self {
            Self::Common => 56,
            Self::Notify => 2, // notification-data feature is not negotiated here
            Self::Isr | Self::Device => 1,
        }
    }
    fn alignment(self) -> u32 {
        match self {
            Self::Common | Self::Device => 4,
            Self::Notify => 2,
            Self::Isr => 1,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Region {
    pub kind: RegionKind,
    pub id: u8,
    pub bar_index: u8,
    pub bar: Bar,
    pub offset: u32,
    pub length: u32,
    pub notify_multiplier: Option<u32>,
}
/// Capability position only. The decoder never reads the mutable selector or
/// data window. A caller that owns a device may later derive a bounded access.
#[cfg(any(target_arch = "x86_64", test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PciCfg { selector: u8 }
#[cfg(any(target_arch = "x86_64", test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ConfigAccess {
    pub selector: u8,
    pub bar: u8,
    pub offset: u32,
    pub width: u8,
}
#[cfg(any(target_arch = "x86_64", test))]
impl PciCfg {
    /// A PCI_CFG transaction may address only bytes inside another advertised
    /// VirtIO structure. No host BAR mapping or assignment is inferred.
    pub fn access(self, region: Region, relative: u32, width: u8) -> Option<ConfigAccess> {
        if !matches!(width, 1 | 2 | 4) || region.bar_index >= 6 { return None; }
        let n = u32::from(width);
        if relative.checked_add(n)? > region.length { return None; }
        let offset = region.offset.checked_add(relative)?;
        offset.checked_add(n)?;
        if offset % n != 0 { return None; }
        Some(ConfigAccess { selector: self.selector, bar: region.bar_index, offset, width })
    }
}
#[derive(Debug)]
pub(crate) struct Discovery {
    regions: [Option<Region>; MAX_REGIONS],
    len: usize,
    pub ignored_reserved_bar: usize,
    #[cfg(any(target_arch = "x86_64", test))]
    pub pci_cfg: Option<PciCfg>,
    #[cfg(any(target_arch = "x86_64", test))]
    pub message_interrupts_enabled: bool,
}
impl Discovery {
    /// Multiple same-type structures are legal; retain the device's list
    /// order without selecting a BAR or pretending to know its size.
    pub fn regions(&self) -> impl Iterator<Item = Region> + '_ {
        self.regions[..self.len].iter().copied().flatten()
    }
    pub fn has(&self, kind: RegionKind) -> bool {
        self.regions().any(|r| r.kind == kind)
    }
}

/// A checked DWORD reader for conventional PCI config space. The caller
/// supplies read-only access. In particular, do NOT snapshot all 256 bytes:
/// reading PCI_CFG.pci_cfg_data (type 5) can itself trigger a BAR read.
pub(crate) fn discover(mut read: impl FnMut(u16) -> Option<u32>) -> Result<Discovery, Error> {
    let mut word = |offset: u16| {
        if offset > 252 || offset & 3 != 0 {
            return Err(Error::InvalidPointer);
        }
        read(offset).ok_or(Error::Unreadable)
    };
    let id = word(0)?;
    if id as u16 != VENDOR || !(0x1000..=0x107f).contains(&((id >> 16) as u16)) {
        return Err(Error::NotVirtio);
    }
    if ((word(0x0c)? >> 16) & 0x7f) != 0 {
        return Err(Error::UnsupportedHeader);
    }
    if word(4)? & CAP_LIST == 0 {
        return Err(Error::NoCapabilities);
    }
    let mut pointer = word(0x34)? as u8;
    let mut raw = [0; HEADER_BAR_COUNT];
    for (index, bar) in raw.iter_mut().enumerate() {
        *bar = word(0x10 + index as u16 * 4)?;
    }
    let bars = decode_bars(raw);
    let mut seen = 0u64;
    let mut occupied = 0u64;
    let mut caps = Discovery {
        regions: [None; MAX_REGIONS],
        len: 0,
        ignored_reserved_bar: 0,
        #[cfg(any(target_arch = "x86_64", test))]
        pci_cfg: None,
        #[cfg(any(target_arch = "x86_64", test))]
        message_interrupts_enabled: false,
    };
    while pointer != 0 {
        if pointer < 0x40 || pointer > 0xfc || pointer & 3 != 0 {
            return Err(Error::InvalidPointer);
        }
        let bit = 1u64 << (pointer / 4);
        if seen & bit != 0 {
            return Err(Error::CapabilityLoop);
        }
        if occupied & bit != 0 {
            return Err(Error::OverlappingCapability);
        }
        seen |= bit;
        let base = u16::from(pointer);
        let header = word(base)?;
        let cap_id = header as u8;
        let next = (header >> 8) as u8;
        if cap_id != CAP_VENDOR {
            #[cfg(any(target_arch = "x86_64", test))]
            { caps.message_interrupts_enabled |= (cap_id == 0x05 && header & (1 << 16) != 0)
                || (cap_id == 0x11 && header & (1 << 31) != 0); }
            occupied |= bit; // only the generic aligned header was read
            pointer = next;
            continue;
        }
        let cap_len = (header >> 16) as u8;
        let cfg_type = (header >> 24) as u8;
        let end = base
            .checked_add(u16::from(cap_len))
            .ok_or(Error::InvalidLength)?;
        if cap_len < 4 || end > 256 {
            return Err(Error::InvalidLength);
        }
        // Reject links into the body or a backwards capability which covers a
        // previously read header. No length-based access wraps an 8-bit ptr.
        let mut span = 0u64;
        for slot in base / 4..end.div_ceil(4) {
            span |= 1u64 << slot;
        }
        if occupied & span != 0 {
            return Err(Error::OverlappingCapability);
        }
        occupied |= span;
        if let Some(kind) = RegionKind::from_type(cfg_type) {
            let minimum = if kind == RegionKind::Notify { 20 } else { 16 };
            if cap_len < minimum {
                return Err(Error::InvalidLength);
            }
            let control = word(base + 4)?;
            let index = control as u8;
            // The specification requires ignoring reserved BAR values.
            // A later valid candidate can still describe this structure type.
            if index as usize >= HEADER_BAR_COUNT {
                caps.ignored_reserved_bar += 1;
                pointer = next;
                continue;
            }
            let BarSlot::Register(bar) =
                bars.get(index as usize).copied().ok_or(Error::InvalidBar)?
            else {
                return Err(Error::InvalidBar);
            };
            let offset = word(base + 8)?;
            let length = word(base + 12)?;
            if length < kind.minimum_bytes() || offset % kind.alignment() != 0 {
                return Err(Error::InvalidRegion);
            }
            let multiplier = if kind == RegionKind::Notify {
                let m = word(base + 16)?;
                if m != 0 && (m < 4 || !m.is_power_of_two()) {
                    return Err(Error::InvalidNotifyMultiplier);
                }
                Some(m)
            } else {
                None
            };
            *caps.regions.get_mut(caps.len).ok_or(Error::InvalidLength)? = Some(Region {
                kind,
                id: (control >> 8) as u8,
                bar_index: index,
                bar,
                offset,
                length,
                notify_multiplier: multiplier,
            });
            caps.len += 1;
        }
        if cfg_type == 5 {
            if cap_len < 20 { return Err(Error::InvalidLength); }
            // First valid capability in device preference order. Do not read
            // any selector fields or data, including the final DWORD.
            #[cfg(any(target_arch = "x86_64", test))]
            if caps.pci_cfg.is_none() {
                caps.pci_cfg = Some(PciCfg { selector: pointer });
            }
        }
        // Shared memory and reserved types are intentionally not consumed.
        pointer = next;
    }
    if ![RegionKind::Common, RegionKind::Notify, RegionKind::Isr]
        .iter()
        .all(|&kind| caps.has(kind))
    {
        return Err(Error::MissingRequired);
    }
    Ok(caps)
}

#[cfg(any(target_arch = "aarch64", test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Window {
    pub io: bool,
    pub pci_base: u64,
    pub cpu_base: u64,
    pub length: u64,
}
#[cfg(any(target_arch = "aarch64", test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Placement {
    Unassigned,
    Overflow,
    OutsideWindow,
    AmbiguousWindow,
    /// Fits a firmware-described bridge window, NOT proof of actual BAR size.
    /// No consumer may map or use these addresses until ownership/size are
    /// established by an authorized transport driver.
    Candidate {
        pci: u64,
        cpu: u64,
    },
}
#[cfg(any(target_arch = "aarch64", test))]
pub(crate) fn placement(region: Region, windows: impl Iterator<Item = Window>) -> Placement {
    if region.bar.base == 0 {
        return Placement::Unassigned;
    }
    let Some(start) = region.bar.base.checked_add(u64::from(region.offset)) else {
        return Placement::Overflow;
    };
    let Some(end) = start.checked_add(u64::from(region.length)) else {
        return Placement::Overflow;
    };
    if region.length == 0 || (region.bar.kind != BarKind::Memory64 && end > 1 << 32) {
        return Placement::Overflow;
    }
    let mut candidate = None;
    for window in windows {
        if window.io != (region.bar.kind == BarKind::Io) || window.length == 0 {
            continue;
        }
        let (Some(pci_end), Some(cpu_end)) = (
            window.pci_base.checked_add(window.length),
            window.cpu_base.checked_add(window.length),
        ) else {
            return Placement::Overflow;
        };
        // Require the BAR base and capability's full extent in one window.
        if region.bar.base < window.pci_base || end > pci_end {
            continue;
        }
        let Some(cpu) = window.cpu_base.checked_add(start - window.pci_base) else {
            return Placement::Overflow;
        };
        if !cpu
            .checked_add(u64::from(region.length))
            .is_some_and(|e| e <= cpu_end)
        {
            return Placement::Overflow;
        }
        if candidate
            .replace(Placement::Candidate { pci: start, cpu })
            .is_some()
        {
            return Placement::AmbiguousWindow;
        }
    }
    candidate.unwrap_or(Placement::OutsideWindow)
}
