//! Conservative PCI Enhanced Allocation (EA) endpoint extent witness.
//! Pure read-only configuration decoding; no BAR sizing, MMIO or ownership.
//!
//! Format: Linux v6.15 include/uapi/linux/pci_regs.h (PCI_EA_*) and
//! drivers/pci/pci.c (pci_ea_init, pci_ea_read). This is a deliberately
//! restricted fixed, non-prefetchable, legacy-BAR-matching subset.

const CONFIG_END: usize = 256;
const CAPABILITY_START: usize = 0x40;
const CAP_ID_EA: u8 = 0x14;
const PHYS_LIMIT: u64 = 1 << 52;
const PAGE: u64 = 4096;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct DeviceKey {
    pub(super) bus: u8,
    pub(super) slot: u8,
    pub(super) function: u8,
    pub(super) vendor: u16,
    pub(super) device: u16,
    /// Class/subclass/programming interface (24 bits), no revision.
    pub(super) class: u32,
    pub(super) header: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct AssignedMemory {
    pub(super) base: u64,
    pub(super) wide: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Error {
    InvalidDevice,
    ConfigurationUnavailable,
    IdentityChanged,
    NoCapability,
    CapabilityChain,
    UnsupportedCapability,
    DuplicateCapability,
    EntryBounds,
    UnsupportedEntry,
    DuplicateBar,
    OverlappingEntries,
    ExtentOverflow,
    NoEnabledEntry,
    NotFixedMemory,
    AssignmentMismatch,
    InvalidExtent,
    Unstable,
}

/// An authoritative extent only for the EA capability and assigned BAR
/// observed on this exact endpoint. It is not a scanner ownership token.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct ExtentWitness {
    key: DeviceKey,
    bar: u8,
    base: u64,
    size: u64,
    capability_offset: u8,
    entry_offset: u8,
    command: u16,
}

impl ExtentWitness {
    pub(super) fn key(&self) -> DeviceKey { self.key }
    pub(super) fn bar(&self) -> u8 { self.bar }
    pub(super) fn base(&self) -> u64 { self.base }
    pub(super) fn size(&self) -> u64 { self.size }
    pub(super) fn capability_offset(&self) -> u8 { self.capability_offset }
    pub(super) fn entry_offset(&self) -> u8 { self.entry_offset }
    pub(super) fn command(&self) -> u16 { self.command }
}

#[derive(Debug, Eq, PartialEq)]
struct Trace {
    words: [u32; CONFIG_END / 4],
    seen: u64,
}

impl Trace {
    fn new() -> Self {
        Self { words: [0; CONFIG_END / 4], seen: 0 }
    }

    fn read(&mut self, at: usize, reader: &mut impl FnMut(u8) -> u32) -> Result<u32, Error> {
        if at & 3 != 0 || at > CONFIG_END - 4 {
            return Err(Error::EntryBounds);
        }
        let bit = 1u64 << (at / 4);
        if self.seen & bit != 0 {
            return Ok(self.words[at / 4]);
        }
        let value = reader(at as u8);
        if value == u32::MAX {
            return Err(Error::ConfigurationUnavailable);
        }
        self.seen |= bit;
        self.words[at / 4] = value;
        Ok(value)
    }
}

/// Read only necessary registers and require the complete successful
/// observation to be byte-identical across two traversals. The native
/// caller must hold the PCI config selector lock and check the assigned BAR
/// again afterward. No broad config-space reads (e.g. data windows).
pub(super) fn observe(
    key: DeviceKey,
    bar: u8,
    assigned: AssignedMemory,
    mut reader: impl FnMut(u8) -> u32,
) -> Result<ExtentWitness, Error> {
    if key.slot >= 32 || key.function >= 8 || key.vendor == 0 || key.vendor == u16::MAX
        || key.header & 0x7f != 0 || key.class >= 1 << 24 || bar >= 6
        || assigned.base == 0
    {
        return Err(Error::InvalidDevice);
    }
    let (a, trace_a) = read_once(key, bar, assigned, &mut reader)?;
    let (b, trace_b) = read_once(key, bar, assigned, &mut reader).map_err(|_| Error::Unstable)?;
    if a != b || trace_a != trace_b {
        return Err(Error::Unstable);
    }
    Ok(a)
}

pub(super) fn capability_span(header: u32) -> Result<usize, Error> {
    // Limit this walker to known endpoint capabilities and monotonically
    // increasing links. Do not follow an unknown header into a potential
    // side-effectful indirect data register.
    let flags = (header >> 16) as u16;
    match header as u8 {
        0x01 | 0x03 | 0x0d => Ok(8), // PM, VPD, subsystem ID
        0x05 => {
            let wide = flags & 0x80 != 0;
            let mask = flags & 0x100 != 0;
            Ok(match (wide, mask) {
                (false, false) => 12,
                (true, false) => 16,
                (false, true) => 20,
                (true, true) => 24,
            })
        }
        0x09 => {
            let len = (flags & 0xff) as usize;
            if len < 4 { return Err(Error::CapabilityChain); }
            Ok(len.div_ceil(4) * 4)
        }
        0x10 => match (flags & 0xf, (flags >> 4) & 0xf) {
            (1, 0 | 1) => Ok(0x14),
            (1, 9) => Ok(0x0c),
            (2, 0 | 1) => Ok(0x34),
            (2, 9) => Ok(0x2c),
            _ => Err(Error::UnsupportedCapability),
        },
        0x11 => Ok(12), // MSI-X
        _ => Err(Error::UnsupportedCapability),
    }
}

fn read_once(
    key: DeviceKey,
    requested: u8,
    assigned: AssignedMemory,
    reader: &mut impl FnMut(u8) -> u32,
) -> Result<(ExtentWitness, Trace), Error> {
    let mut trace = Trace::new();
    let identity = trace.read(0, reader)?;
    let class_revision = trace.read(8, reader)?;
    let header = trace.read(12, reader)?;
    if identity != u32::from(key.vendor) | (u32::from(key.device) << 16)
        || class_revision >> 8 != key.class || (header >> 16) as u8 != key.header
    {
        return Err(Error::IdentityChanged);
    }
    let command = trace.read(4, reader)?;
    if command & (1 << 20) == 0 { return Err(Error::NoCapability); }
    let mut at = (trace.read(0x34, reader)? & 0xff) as usize;
    let mut seen_ea = false;
    let mut selected = None;
    while at != 0 {
        if at < CAPABILITY_START || at & 3 != 0 || at > CONFIG_END - 4 {
            return Err(Error::CapabilityChain);
        }
        let cap = trace.read(at, reader)?;
        let next = ((cap >> 8) & 0xff) as usize;
        let limit = if next == 0 { CONFIG_END } else { next };
        if limit < at + 4 || limit & 3 != 0 || limit > CONFIG_END {
            return Err(Error::CapabilityChain);
        }
        if cap as u8 == CAP_ID_EA {
            if seen_ea { return Err(Error::DuplicateCapability); }
            seen_ea = true;
            selected = parse_ea(key, requested, assigned, command as u16, at, cap, limit,
                &mut trace, reader)?;
        } else {
            let span = capability_span(cap)?;
            if at + span > limit { return Err(Error::CapabilityChain); }
        }
        at = next;
    }
    if !seen_ea { return Err(Error::NoCapability); }
    let witness = selected.ok_or(Error::NoEnabledEntry)?;
    Ok((witness, trace))
}

#[derive(Clone, Copy)]
struct EntryRange {
    start: u64,
    end: u64,
    memory: bool,
}

fn parse_ea(
    key: DeviceKey,
    requested: u8,
    assigned: AssignedMemory,
    command: u16,
    cap_at: usize,
    cap: u32,
    limit: usize,
    trace: &mut Trace,
    reader: &mut impl FnMut(u8) -> u32,
) -> Result<Option<ExtentWitness>, Error> {
    let count = ((cap >> 16) & 0x3f) as usize;
    let mut cursor = cap_at + 4; // Type-0 endpoint only.
    let mut ranges: [Option<EntryRange>; 6] = [None; 6];
    let mut selected = None;
    for _ in 0..count {
        if cursor + 4 > limit {
            return Err(Error::EntryBounds);
        }
        let header = trace.read(cursor, reader)?;
        let bytes = (((header & 7) + 1) * 4) as usize;
        let next = cursor + bytes;
        if next > limit {
            return Err(Error::EntryBounds);
        }
        if header & (1 << 31) == 0 {
            // Disabled entries cannot confer an extent. Read no payload.
            cursor = next;
            continue;
        }
        let bei = ((header >> 4) & 0xf) as usize;
        let property = ((header >> 8) & 0xff) as u8;
        // Exact endpoint BAR resource properties only. No fallback from
        // unsupported secondary properties, bridge or VF resources.
        if bei >= 6 || property > 2 {
            return Err(Error::UnsupportedEntry);
        }
        if ranges[bei].is_some() { return Err(Error::DuplicateBar); }
        if bytes < 12 { return Err(Error::EntryBounds); }
        let base_lo = trace.read(cursor + 4, reader)?;
        let max_lo = trace.read(cursor + 8, reader)?;
        if base_lo & 1 != 0 || max_lo & 1 != 0 {
            return Err(Error::UnsupportedEntry);
        }
        let base_wide = base_lo & 2 != 0;
        let max_wide = max_lo & 2 != 0;
        if bytes != 12 + usize::from(base_wide) * 4 + usize::from(max_wide) * 4 {
            return Err(Error::EntryBounds);
        }
        let mut upper = cursor + 12;
        let mut base = u64::from(base_lo & !3);
        let mut max = u64::from(max_lo | 3);
        if base_wide {
            base |= u64::from(trace.read(upper, reader)?) << 32;
            upper += 4;
        }
        if max_wide {
            max |= u64::from(trace.read(upper, reader)?) << 32;
        }
        let size = max.checked_add(1).ok_or(Error::ExtentOverflow)?;
        let end = base.checked_add(size).ok_or(Error::ExtentOverflow)?;
        let memory = property != 2;
        if base == 0 || end > if memory { PHYS_LIMIT } else { 1 << 32 } {
            return Err(Error::InvalidExtent);
        }
        if ranges.iter().flatten().any(|r| r.memory == memory && base < r.end && r.start < end) {
            return Err(Error::OverlappingEntries);
        }
        ranges[bei] = Some(EntryRange { start: base, end, memory });

        if bei == usize::from(requested) {
            // Enabled, hardware-initialized, non-prefetchable memory.
            // Writable or differently typed EA resources are not admitted
            // by this read-only proof, even if they might be valid PCI.
            if property != 0 || header & (1 << 30) != 0 {
                return Err(Error::NotFixedMemory);
            }
            if base != assigned.base || (!assigned.wide && (base_wide || max_wide || end > 1 << 32)) {
                return Err(Error::AssignmentMismatch);
            }
            if size < PAGE || !size.is_power_of_two() || base < 0x10_0000
                || base & (size - 1) != 0
            {
                return Err(Error::InvalidExtent);
            }
            selected = Some(ExtentWitness { key, bar: requested, base, size,
                capability_offset: cap_at as u8, entry_offset: cursor as u8, command });
        }
        cursor = next;
    }
    Ok(selected)
}
