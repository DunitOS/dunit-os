//! Checked, allocation-free discovery of the direct FDT generic ECAM host.
//! No address from PCI config space is interpreted as CPU MMIO here.
const BUS_BYTES: u64 = 1 << 20;
const FUNCTION_BYTES: u64 = 1 << 12;
const PHYS_LIMIT: u64 = 1 << 48;
const MAX_WINDOWS: usize = 8;
const MAX_DEPTH: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Error {
    InvalidFdt,
    DuplicateProperty,
    AmbiguousHost,
    UnsupportedHost,
    InvalidAperture,
    InvalidWindow,
    OverlappingWindow,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Range {
    pub base: u64,
    pub length: u64,
}
impl Range {
    pub fn end(self) -> Option<u64> {
        (self.length != 0).then_some(())?;
        self.base.checked_add(self.length)
    }
    pub fn overlaps(self, other: Self) -> bool {
        match (self.end(), other.end()) {
            (Some(end), Some(other_end)) => self.base < other_end && other.base < end,
            _ => true, // malformed intervals cannot establish disjoint ownership
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Space {
    Io,
    Memory32,
    Memory64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Window {
    pub space: Space,
    pub prefetch: bool,
    pub pci: Range,
    pub cpu: Range,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Host {
    pub ecam: Range,
    pub first_bus: u8,
    pub last_bus: u8,
    windows: [Option<Window>; MAX_WINDOWS],
}
impl Host {
    pub fn windows(&self) -> impl Iterator<Item = Window> + '_ {
        self.windows.iter().copied().flatten()
    }

    pub fn function_page(&self, bdf: Bdf) -> Option<u64> {
        if bdf.bus < self.first_bus
            || bdf.bus > self.last_bus
            || bdf.device >= 32
            || bdf.function >= 8
        {
            return None;
        }
        let offset = u64::from(bdf.bus - self.first_bus) * BUS_BYTES
            + (u64::from(bdf.device) << 15)
            + u64::from(bdf.function) * FUNCTION_BYTES;
        (offset.checked_add(FUNCTION_BYTES)? <= self.ecam.length)
            .then_some(self.ecam.base.checked_add(offset)?)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Bdf {
    pub bus: u8,
    pub device: u8,
    pub function: u8,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Device {
    pub bdf: Bdf,
    pub vendor: u16,
    pub device: u16,
    pub class: u8,
    pub subclass: u8,
    pub prog_if: u8,
    pub header: u8,
}
impl Device {
    pub fn decode(bdf: Bdf, id: u32, class: u32, header: u32) -> Option<Self> {
        let vendor = id as u16;
        if vendor == 0xffff || vendor == 0 {
            return None;
        }
        Some(Self {
            bdf,
            vendor,
            device: (id >> 16) as u16,
            class: (class >> 24) as u8,
            subclass: (class >> 16) as u8,
            prog_if: (class >> 8) as u8,
            header: (header >> 16) as u8,
        })
    }
}

/// Follow the conventional function-0/multifunction discovery rule. The
/// callback may fail on an inaccessible function page. No BAR reads or writes,
/// interrupt programming, bridge reconfiguration or DMA are performed.
pub(super) fn enumerate<E>(
    host: &Host,
    mut read: impl FnMut(Bdf) -> Result<Option<Device>, E>,
    mut visit: impl FnMut(Device) -> Result<(), E>,
) -> Result<usize, E> {
    let mut count = 0;
    for bus in host.first_bus..=host.last_bus {
        for device in 0..32 {
            let bdf = Bdf {
                bus,
                device,
                function: 0,
            };
            if let Some(first) = read(bdf)? {
                count += 1;
                visit(first)?;
                if first.header & 0x80 != 0 {
                    for function in 1..8 {
                        if let Some(entry) = read(Bdf { function, ..bdf })? {
                            count += 1;
                            visit(entry)?;
                        }
                    }
                }
            }
        }
    }
    Ok(count)
}

fn cell(bytes: &[u8]) -> Option<u32> {
    Some(u32::from_be_bytes(bytes.try_into().ok()?))
}
fn cells(bytes: &[u8]) -> Option<u64> {
    match bytes.len() {
        4 => Some(u64::from(cell(bytes)?)),
        8 => Some(u64::from_be_bytes(bytes.try_into().ok()?)),
        _ => None,
    }
}
fn range(base: u64, length: u64) -> Option<Range> {
    let range = Range { base, length };
    (base != 0 && range.end()? <= PHYS_LIMIT).then_some(range)
}

#[derive(Default)]
struct Props<'a> {
    addr_cells: Option<&'a [u8]>,
    size_cells: Option<&'a [u8]>,
    compatible: Option<&'a [u8]>,
    status: Option<&'a [u8]>,
    device_type: Option<&'a [u8]>,
    reg: Option<&'a [u8]>,
    bus_range: Option<&'a [u8]>,
    ranges: Option<&'a [u8]>,
    domain: Option<&'a [u8]>,
}
impl<'a> Props<'a> {
    fn insert(&mut self, name: &[u8], value: &'a [u8]) -> Result<(), Error> {
        let slot = match name {
            b"#address-cells" => &mut self.addr_cells,
            b"#size-cells" => &mut self.size_cells,
            b"compatible" => &mut self.compatible,
            b"status" => &mut self.status,
            b"device_type" => &mut self.device_type,
            b"reg" => &mut self.reg,
            b"bus-range" => &mut self.bus_range,
            b"ranges" => &mut self.ranges,
            b"linux,pci-domain" => &mut self.domain,
            _ => return Ok(()),
        };
        if slot.replace(value).is_some() {
            return Err(Error::DuplicateProperty);
        }
        Ok(())
    }

    fn host(&self, root: &Self) -> Result<Option<Host>, Error> {
        let Some(ids) = self.compatible else {
            return Ok(None);
        };
        if !ids
            .split(|&v| v == 0)
            .any(|s| s == b"pci-host-ecam-generic")
        {
            return Ok(None);
        }
        if ids.last() != Some(&0) {
            return Err(Error::InvalidFdt);
        }
        if self.status.is_some_and(|s| s != b"ok\0" && s != b"okay\0") {
            return Ok(None);
        }
        if self.device_type != Some(b"pci\0")
            || self.addr_cells.and_then(cell) != Some(3)
            || self.size_cells.and_then(cell) != Some(2)
            || self.domain.is_some_and(|d| cell(d) != Some(0))
        {
            return Err(Error::UnsupportedHost);
        }
        let a = root
            .addr_cells
            .and_then(cell)
            .filter(|n| matches!(*n, 1 | 2))
            .ok_or(Error::UnsupportedHost)? as usize
            * 4;
        let s = root
            .size_cells
            .and_then(cell)
            .filter(|n| matches!(*n, 1 | 2))
            .ok_or(Error::UnsupportedHost)? as usize
            * 4;
        let reg = self
            .reg
            .filter(|r| r.len() == a + s)
            .ok_or(Error::InvalidAperture)?;
        let ecam = range(
            cells(&reg[..a]).ok_or(Error::InvalidAperture)?,
            cells(&reg[a..]).ok_or(Error::InvalidAperture)?,
        )
        .ok_or(Error::InvalidAperture)?;
        let bus = self
            .bus_range
            .filter(|b| b.len() == 8)
            .ok_or(Error::InvalidAperture)?;
        let first = cell(&bus[..4]).ok_or(Error::InvalidAperture)?;
        let last = cell(&bus[4..]).ok_or(Error::InvalidAperture)?;
        if first > last
            || last > 255
            || ecam.base % BUS_BYTES != 0
            || ecam.length != (u64::from(last - first) + 1) * BUS_BYTES
        {
            return Err(Error::InvalidAperture);
        }
        let mut host = Host {
            ecam,
            first_bus: first as u8,
            last_bus: last as u8,
            windows: [None; MAX_WINDOWS],
        };
        let stride = 12 + a + 8;
        let data = self
            .ranges
            .filter(|r| !r.is_empty() && r.len() % stride == 0 && r.len() / stride <= MAX_WINDOWS)
            .ok_or(Error::InvalidWindow)?;
        for (index, row) in data.chunks_exact(stride).enumerate() {
            let hi = cell(&row[..4]).ok_or(Error::InvalidWindow)?;
            // For this direct generic-host binding, reject aliased or unknown
            // flags and nonzero bus/device/function/register bits.
            if hi & !0x4300_0000 != 0 {
                return Err(Error::InvalidWindow);
            }
            let prefetch = hi & 0x4000_0000 != 0;
            let space = match (hi >> 24) & 3 {
                1 if !prefetch => Space::Io,
                2 => Space::Memory32,
                3 => Space::Memory64,
                _ => return Err(Error::InvalidWindow),
            };
            let length = cells(&row[12 + a..]).ok_or(Error::InvalidWindow)?;
            let cpu = range(cells(&row[12..12 + a]).ok_or(Error::InvalidWindow)?, length)
                .ok_or(Error::InvalidWindow)?;
            let pci = Range {
                base: cells(&row[4..12]).ok_or(Error::InvalidWindow)?,
                length,
            };
            let end = pci.end().ok_or(Error::InvalidWindow)?;
            if space != Space::Memory64 && end > 1 << 32 {
                return Err(Error::InvalidWindow);
            }
            if cpu.overlaps(ecam)
                || host.windows().any(|w| {
                    w.cpu.overlaps(cpu)
                        || ((w.space == Space::Io) == (space == Space::Io) && w.pci.overlaps(pci))
                })
            {
                return Err(Error::OverlappingWindow);
            }
            host.windows[index] = Some(Window {
                space,
                prefetch,
                pci,
                cpu,
            });
        }
        if !host.windows().any(|w| w.space != Space::Io) {
            return Err(Error::InvalidWindow);
        }
        Ok(Some(host))
    }
}

/// Walk only the bounded FDT structure grammar; retain properties from the
/// root and its immediate children. No unchecked slice or recursive traversal
/// of a malformed DTB. Parent address translation for nested buses is not
/// supported by this bootstrap path.
pub(super) fn discover(blob: &[u8]) -> Result<Option<Host>, Error> {
    fn be(blob: &[u8], at: usize) -> Option<usize> {
        Some(cell(blob.get(at..at.checked_add(4)?)?)? as usize)
    }
    fn take<'a>(blob: &'a [u8], at: &mut usize, length: usize) -> Option<&'a [u8]> {
        let end = at.checked_add(length)?;
        let bytes = blob.get(*at..end)?;
        *at = end.checked_next_multiple_of(4)?;
        (*at <= blob.len()).then_some(bytes)
    }
    const INVALID: Error = Error::InvalidFdt;
    let field = |at| be(blob, at).ok_or(INVALID);
    if field(0)? != 0xd00dfeed || field(20)? != 17 || field(24)? > 17 {
        return Err(INVALID);
    }
    let total = field(4)?;
    let dt = field(8)?;
    let strings = field(12)?;
    let reserve = field(16)?;
    let dlen = field(36)?;
    let slen = field(32)?;
    if total < 40
        || total > blob.len()
        || dt < 40
        || dt % 4 != 0
        || strings < 40
        || reserve < 40
        || reserve % 8 != 0
        || reserve.checked_add(16).ok_or(INVALID)? > total
    {
        return Err(INVALID);
    }
    let dend = dt
        .checked_add(dlen)
        .filter(|&x| x <= total)
        .ok_or(INVALID)?;
    let send = strings
        .checked_add(slen)
        .filter(|&x| x <= total)
        .ok_or(INVALID)?;
    if dt < send && strings < dend {
        return Err(INVALID);
    }
    // The memory reservation block is a list of 64-bit address/size pairs in
    // this FDT version. Verify its zero terminator without walking any
    // structure or strings bytes as reservations.
    let mut cursor = reserve;
    loop {
        let end = cursor.checked_add(16).ok_or(INVALID)?;
        if end > total || (cursor < dend && dt < end) || (cursor < send && strings < end) {
            return Err(INVALID);
        }
        let address = u64::from_be_bytes(blob[cursor..cursor + 8].try_into().map_err(|_| INVALID)?);
        let size = u64::from_be_bytes(blob[cursor + 8..end].try_into().map_err(|_| INVALID)?);
        if address == 0 && size == 0 {
            break;
        }
        if size == 0 || address.checked_add(size).is_none() {
            return Err(INVALID);
        }
        cursor = end;
    }
    let structure = &blob[dt..dend];
    let names = &blob[strings..send];
    let mut root = Props::default();
    let mut child = Props::default();
    let mut found = None;
    let mut saw_root = false;
    let mut depth = 0;
    let mut props_open = [false; MAX_DEPTH];
    let mut at = 0;
    while at < structure.len() {
        let token = be(structure, at).ok_or(INVALID)?;
        at += 4;
        match token {
            1 => {
                let name_len = structure
                    .get(at..)
                    .and_then(|b| b.iter().position(|&x| x == 0))
                    .ok_or(INVALID)?;
                let name = take(structure, &mut at, name_len + 1).ok_or(INVALID)?;
                core::str::from_utf8(&name[..name_len]).map_err(|_| INVALID)?;
                if depth == 0 {
                    if saw_root || name != b"\0" {
                        return Err(INVALID);
                    }
                    saw_root = true;
                } else {
                    if name_len == 0 || depth >= MAX_DEPTH {
                        return Err(INVALID);
                    }
                    props_open[depth - 1] = false;
                }
                if depth == 1 {
                    child = Props::default();
                }
                props_open[depth] = true;
                depth += 1;
            }
            2 => {
                if depth == 0 {
                    return Err(INVALID);
                }
                if depth == 2 {
                    if let Some(host) = child.host(&root)? {
                        if found.replace(host).is_some() {
                            return Err(Error::AmbiguousHost);
                        }
                    }
                }
                depth -= 1;
            }
            3 => {
                if depth == 0 || !props_open[depth - 1] {
                    return Err(INVALID);
                }
                let length = be(structure, at).ok_or(INVALID)?;
                let offset = be(structure, at + 4).ok_or(INVALID)?;
                at += 8;
                let data = take(structure, &mut at, length).ok_or(INVALID)?;
                let tail = names.get(offset..).ok_or(INVALID)?;
                let length = tail.iter().position(|&b| b == 0).ok_or(INVALID)?;
                let key = &tail[..length];
                if length == 0 || core::str::from_utf8(key).is_err()
                    || (matches!(key, b"#address-cells" | b"#size-cells") && cell(data).is_none())
                {
                    return Err(INVALID);
                }
                if depth == 1 {
                    root.insert(&tail[..length], data)?;
                }
                if depth == 2 {
                    child.insert(&tail[..length], data)?;
                }
            }
            4 => {}
            9 if depth == 0 && saw_root && at == structure.len() => {
                if root.addr_cells.is_some_and(|p| cell(p).is_none())
                    || root.size_cells.is_some_and(|p| cell(p).is_none())
                {
                    return Err(INVALID);
                }
                return Ok(found);
            }
            _ => return Err(INVALID),
        }
    }
    Err(INVALID)
}
