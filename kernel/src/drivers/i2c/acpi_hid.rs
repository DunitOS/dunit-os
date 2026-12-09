//! Static ACPI discovery for HID-over-I2C devices and AMD I2C controllers.
//!
//! Walk namespace declarations and literal resource templates. Fail closed
//! on objects that need AML evaluation or namespace lookup we cannot resolve.

use alloc::string::String;
use alloc::vec::Vec;

const ACPI_HEADER_LEN: usize = 36;
const MAX_NAMESPACE_DEPTH: usize = 32;
const MAX_DSM_DEPTH: usize = 8;
// HID-over-I2C _DSM UUID in AML byte order.
const I2C_HID_DSM_UUID: [u8; 16] = [
    0xF7, 0xF6, 0xDF, 0x3C, 0x67, 0x42, 0x55, 0x45, 0xAD, 0x05, 0xB3, 0x0A, 0x3D, 0x89, 0x38, 0xDE,
];
type NameSeg = [u8; 4];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AmdController {
    Amd0010,
    Amdi0010,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControllerBinding {
    /// Static, enabled PCI binding on segment 0 and bus 0.
    Pci((u8, u8, u8)),
    AmdMmio {
        kind: AmdController,
        base: u64,
        length: u32,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct I2cHidAcpiCandidate {
    pub slave_addr: u16,
    pub speed_hz: u32,
    pub hid_desc_reg: Option<u16>,
    pub controller: Option<ControllerBinding>,
    pub resource_source: String,
    pub device_id: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AmlI2cDiscovery {
    pub hid_candidates: Vec<I2cHidAcpiCandidate>,
}

fn le_u16(bytes: &[u8]) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(..2)?.try_into().ok()?))
}

fn le_u32(bytes: &[u8]) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(..4)?.try_into().ok()?))
}

// PkgLength includes its own encoded width. A package never runs past the
// end of its enclosing term list, even when an inner length is corrupt.
fn package(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
    let lead = *bytes.first()?;
    let width = 1 + (lead >> 6) as usize;
    if width == 1 {
        let end = (lead & 0x3F) as usize;
        return Some((bytes.get(1..end)?, bytes.get(end..)?));
    }
    if lead & 0x30 != 0 {
        return None;
    }
    let mut end = (lead & 0x0F) as usize;
    for (index, byte) in bytes.get(1..width)?.iter().enumerate() {
        end |= (*byte as usize) << (4 + 8 * index);
    }
    Some((bytes.get(width..end)?, bytes.get(end..)?))
}

struct Name<'a> {
    root: bool,
    parents: usize,
    segments: &'a [u8],
}

impl Name<'_> {
    fn local(&self) -> Option<&NameSeg> {
        if self.root || self.parents != 0 {
            return None;
        }
        self.segments.try_into().ok()
    }

    fn path(&self, scope: Option<&[NameSeg]>) -> Option<Vec<NameSeg>> {
        let prefix = if self.root {
            &[][..]
        } else {
            let scope = scope?;
            scope.get(..scope.len().checked_sub(self.parents)?)?
        };
        let mut path = Vec::from(prefix);
        path.extend(
            self.segments
                .chunks_exact(4)
                .map(|segment| [segment[0], segment[1], segment[2], segment[3]]),
        );
        Some(path)
    }
}

fn valid_name_segment(segment: &[u8]) -> bool {
    segment
        .first()
        .is_some_and(|c| *c == b'_' || c.is_ascii_uppercase())
        && segment[1..]
            .iter()
            .all(|c| *c == b'_' || c.is_ascii_uppercase() || c.is_ascii_digit())
}

fn aml_name(mut bytes: &[u8]) -> Option<(Name<'_>, &[u8])> {
    let root = bytes.first() == Some(&b'\\');
    let mut parents = 0;
    if root {
        bytes = &bytes[1..];
    } else {
        while let [b'^', tail @ ..] = bytes {
            parents += 1;
            bytes = tail;
        }
    }
    let (count, names) = match bytes {
        [0, tail @ ..] => (0, tail),
        [0x2E, tail @ ..] => (2, tail),
        [0x2F, count, tail @ ..] if *count != 0 => (*count as usize, tail),
        _ => (1, bytes),
    };
    let (segments, rest) = names.split_at_checked(count * 4)?;
    if !segments.chunks_exact(4).all(valid_name_segment) {
        return None;
    }
    Some((
        Name {
            root,
            parents,
            segments,
        },
        rest,
    ))
}

fn integer(bytes: &[u8]) -> Option<(u64, &[u8])> {
    let (&opcode, tail) = bytes.split_first()?;
    let width = match opcode {
        0x00 => return Some((0, tail)),
        0x01 => return Some((1, tail)),
        0xFF => return Some((u64::MAX, tail)),
        0x0A => 1,
        0x0B => 2,
        0x0C => 4,
        0x0E => 8,
        _ => return None,
    };
    let (value, rest) = tail.split_at_checked(width)?;
    let mut padded = [0; 8];
    padded[..width].copy_from_slice(value);
    Some((u64::from_le_bytes(padded), rest))
}

fn string(bytes: &[u8]) -> Option<(&str, &[u8])> {
    let bytes = bytes.strip_prefix(&[0x0D])?;
    let end = bytes.iter().position(|byte| *byte == 0)?;
    Some((core::str::from_utf8(&bytes[..end]).ok()?, &bytes[end + 1..]))
}

fn data_object(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
    let rest = match *bytes.first()? {
        0x00 | 0x01 | 0x0A..=0x0C | 0x0E | 0xFF => integer(bytes)?.1,
        0x0D => string(bytes)?.1,
        0x11..=0x13 => package(&bytes[1..])?.1,
        _ => aml_name(bytes)?.1,
    };
    Some((&bytes[..bytes.len() - rest.len()], rest))
}

fn buffer(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
    let (body, rest) = package(bytes.strip_prefix(&[0x11])?)?;
    let (size, initializer) = integer(body)?;
    (size == initializer.len() as u64).then_some((initializer, rest))
}

#[derive(Clone, Copy)]
enum Object<'a> {
    Value(&'a [u8]),
    Method { flags: u8, body: &'a [u8] },
    Unresolved,
}

impl<'a> Object<'a> {
    fn value(self) -> Option<&'a [u8]> {
        match self {
            Self::Value(value) => Some(value),
            Self::Method { flags, body } if flags & 7 == 0 => {
                let (value, rest) = data_object(body.strip_prefix(&[0xA4])?)?;
                rest.is_empty().then_some(value)
            }
            _ => None,
        }
    }
}

#[derive(Default)]
struct Properties<'a> {
    hid: Option<Object<'a>>,
    cid: Option<Object<'a>>,
    crs: Option<Object<'a>>,
    dsm: Option<Object<'a>>,
    adr: Option<Object<'a>>,
    seg: Option<Object<'a>>,
    bbn: Option<Object<'a>>,
    sta: Option<Object<'a>>,
}

impl<'a> Properties<'a> {
    fn unresolved() -> Self {
        let value = Some(Object::Unresolved);
        Self {
            hid: value,
            cid: value,
            crs: value,
            dsm: value,
            adr: value,
            seg: value,
            bbn: value,
            sta: value,
        }
    }

    fn record(&mut self, segment: &NameSeg, object: Object<'a>) {
        let slot = match segment {
            b"_HID" => &mut self.hid,
            b"_CID" => &mut self.cid,
            b"_CRS" => &mut self.crs,
            b"_DSM" => &mut self.dsm,
            b"_ADR" => &mut self.adr,
            b"_SEG" => &mut self.seg,
            b"_BBN" => &mut self.bbn,
            b"_STA" => &mut self.sta,
            _ => return,
        };
        *slot = Some(if slot.is_none() {
            object
        } else {
            Object::Unresolved
        });
    }

    fn is_empty(&self) -> bool {
        [
            self.hid, self.cid, self.crs, self.dsm, self.adr, self.seg, self.bbn, self.sta,
        ]
        .iter()
        .all(Option::is_none)
    }
}

#[derive(Default)]
struct Namespace<'a> {
    devices: Vec<NamespaceDevice<'a>>,
    scopes: Vec<NamespaceScope<'a>>,
    unexamined_binding_terms: bool,
}

struct NamespaceDevice<'a> {
    path: Option<Vec<NameSeg>>,
    properties: Properties<'a>,
}

// A reopened scope or a qualified Name can supply properties omitted
// from the Device term list.
struct NamespaceScope<'a> {
    path: Option<Vec<NameSeg>>,
    leaf: Option<NameSeg>,
    properties: Properties<'a>,
}

impl<'a> Namespace<'a> {
    fn record(
        &mut self,
        properties: &mut Properties<'a>,
        path: Option<&[NameSeg]>,
        name: &Name<'_>,
        object: Object<'a>,
    ) {
        if let Some(segment) = name.local() {
            properties.record(segment, object);
        } else if let Some(mut path) = name.path(path) {
            let Some(segment) = path.pop() else { return };
            let mut properties = Properties::default();
            properties.record(&segment, object);
            self.add_scope(Some(path), None, properties);
        }
    }

    fn add_scope(
        &mut self,
        path: Option<Vec<NameSeg>>,
        leaf: Option<NameSeg>,
        properties: Properties<'a>,
    ) {
        if !properties.is_empty() {
            self.scopes.push(NamespaceScope {
                path,
                leaf,
                properties,
            });
        }
    }

    fn unique_device(&self, path: &[NameSeg]) -> Option<&NamespaceDevice<'a>> {
        let mut matches = self
            .devices
            .iter()
            .filter(|device| device.path.as_deref() == Some(path));
        let device = matches.next()?;
        matches.next().is_none().then_some(device)
    }

    fn property(
        &self,
        device: &NamespaceDevice<'a>,
        field: impl Fn(&Properties<'a>) -> Option<Object<'a>>,
    ) -> Option<Object<'a>> {
        let Some(path) = device.path.as_ref() else {
            return field(&device.properties);
        };
        let reopened = self.scopes.iter().filter_map(|scope| {
            let value = field(&scope.properties)?;
            match &scope.path {
                Some(target) if target == path => Some(value),
                // An unqualified Scope may reopen an ancestor with this leaf.
                None if scope.leaf.as_ref() == path.last() => Some(Object::Unresolved),
                _ => None,
            }
        });
        let mut definitions = field(&device.properties).into_iter().chain(reopened);
        let value = definitions.next()?;
        Some(if definitions.next().is_none() {
            value
        } else {
            Object::Unresolved
        })
    }

    fn enabled(&self, device: &NamespaceDevice<'a>) -> bool {
        self.property(device, |properties| properties.sta)
            .is_none_or(|sta| object_integer(sta).is_some_and(|status| status & 0x0B == 0x0B))
    }

    fn path_enabled(&self, path: &[NameSeg]) -> bool {
        self.devices
            .iter()
            .filter(|device| {
                device
                    .path
                    .as_deref()
                    .is_some_and(|ancestor| path.starts_with(ancestor))
            })
            .all(|ancestor| self.enabled(ancestor))
    }

    fn note_unexamined_terms(&mut self, terms: &[u8]) {
        // Module-level executable AML may define or change any qualified
        // binding property. Occurrences only veto binding; they never
        // supply values or locations.
        self.unexamined_binding_terms |= terms.windows(4).any(|name| {
            matches!(
                name,
                b"_HID" | b"_CID" | b"_CRS" | b"_DSM" | b"_ADR" | b"_SEG" | b"_BBN" | b"_STA"
            )
        });
    }
}

fn aml_term_arg(bytes: &[u8]) -> Option<&[u8]> {
    match bytes {
        [0x60..=0x6E, rest @ ..] | [0x5B, 0x30 | 0x31 | 0x33, rest @ ..] => Some(rest),
        _ => Some(data_object(bytes)?.1),
    }
}

// Namespace declarations that cannot contain child Device terms. In
// particular, consume the entirety of Field and Method packages and never
// try to recover an opcode by searching inside an unrecognized operand.
fn skip_term(bytes: &[u8]) -> Option<&[u8]> {
    match bytes {
        [0x15, args @ ..] | [0x5B, 0x01, args @ ..] => {
            let rest = aml_name(args)?.1;
            rest.get(if bytes[0] == 0x15 { 2 } else { 1 }..)
        }
        [0x5B, 0x02, args @ ..] => Some(aml_name(args)?.1), // Event
        [0x5B, 0x80, args @ ..] => {
            let args = aml_name(args)?.1.get(1..)?;
            aml_term_arg(aml_term_arg(args)?)
        }
        [0x5B, 0x88, args @ ..] => {
            let args = aml_name(args)?.1;
            aml_term_arg(aml_term_arg(aml_term_arg(args)?)?)
        }
        [0x5B, 0x81 | 0x86 | 0x87, args @ ..] => Some(package(args)?.1),
        [0x5B, 0x13, args @ ..] => {
            let args = aml_term_arg(aml_term_arg(aml_term_arg(args)?)?)?;
            Some(aml_name(args)?.1)
        }
        [0x8A..=0x8D | 0x8F, args @ ..] => {
            let args = aml_term_arg(aml_term_arg(args)?)?;
            Some(aml_name(args)?.1)
        }
        [0xA3, rest @ ..] => Some(rest), // Noop
        _ => None,
    }
}

fn walk_namespace<'a>(
    mut terms: &'a [u8],
    path: Option<&[NameSeg]>,
    depth: usize,
    namespace: &mut Namespace<'a>,
) -> Option<Properties<'a>> {
    let mut properties = Properties::default();
    while !terms.is_empty() {
        let next = (|| {
            Some(match terms {
                [0x08, args @ ..] => {
                    let (name, args) = aml_name(args)?;
                    let (value, rest) = data_object(args)?;
                    namespace.record(&mut properties, path, &name, Object::Value(value));
                    rest
                }
                [0x14, args @ ..] => {
                    let (method, rest) = package(args)?;
                    let (name, args) = aml_name(method)?;
                    let (&flags, body) = args.split_first()?;
                    namespace.record(&mut properties, path, &name, Object::Method { flags, body });
                    rest
                }
                [0x06, args @ ..] => {
                    let (alias, rest) = aml_name(aml_name(args)?.1)?;
                    namespace.record(&mut properties, path, &alias, Object::Unresolved);
                    rest
                }
                [0x5B, opcode @ 0x82..=0x85, args @ ..] | [opcode @ 0x10, args @ ..] => {
                    let (object, rest) = package(args)?;
                    if depth >= MAX_NAMESPACE_DEPTH {
                        return None;
                    }
                    if scan_scope(*opcode, object, path, depth + 1, namespace).is_none() {
                        namespace.note_unexamined_terms(object);
                    }
                    rest
                }
                [0xA0..=0xA2, args @ ..] => {
                    let (body, rest) = package(args)?;
                    namespace.note_unexamined_terms(body);
                    rest
                }
                _ => skip_term(terms)?,
            })
        })();
        let Some(next) = next else {
            namespace.note_unexamined_terms(terms);
            return None;
        };
        terms = next;
    }
    Some(properties)
}

fn scan_scope<'a>(
    opcode: u8,
    object: &'a [u8],
    parent_path: Option<&[NameSeg]>,
    depth: usize,
    namespace: &mut Namespace<'a>,
) -> Option<()> {
    let (name, terms) = aml_name(object)?;
    let skip = match opcode {
        0x83 => 6, // Processor ID, PBLK address and length
        0x84 => 3, // PowerResource system level and order
        _ => 0,
    };
    if opcode == 0x82 && name.segments.is_empty() {
        return None;
    }
    // A relative single-segment Scope can refer to an ancestor. Without
    // namespace lookup its descendants cannot establish a PCI address.
    let path = if opcode == 0x10 && name.local().is_some() && parent_path != Some(&[]) {
        None
    } else {
        name.path(parent_path)
    };
    let properties = terms
        .get(skip..)
        .and_then(|terms| walk_namespace(terms, path.as_deref(), depth, namespace))
        .unwrap_or_else(Properties::unresolved);
    if opcode == 0x82 {
        namespace.devices.push(NamespaceDevice { path, properties });
    } else if opcode == 0x10 {
        let leaf = name
            .segments
            .rchunks_exact(4)
            .next()
            .and_then(|segment| segment.try_into().ok());
        namespace.add_scope(path, leaf, properties);
    }
    Some(())
}

fn device_id(value: &[u8]) -> Option<&str> {
    match value {
        [0x0C, 0x41, 0xD0, 0x0C, 0x50] => Some("PNP0C50"),
        [0x0C, 0x41, 0xD0, 0x0A, 0x08] => Some("PNP0A08"),
        [0x0C, 0x41, 0xD0, 0x0A, 0x03] => Some("PNP0A03"),
        _ => {
            let (id, rest) = string(value)?;
            (rest.is_empty() && id.bytes().all(|c| c.is_ascii_alphanumeric())).then_some(id)
        }
    }
}

fn has_hid_cid(value: &[u8]) -> bool {
    if device_id(value) == Some("PNP0C50") {
        return true;
    }
    let Some((body, [])) = value.strip_prefix(&[0x12]).and_then(package) else {
        return false;
    };
    let Some((&count, mut elements)) = body.split_first() else {
        return false;
    };
    let mut matched = false;
    for _ in 0..count {
        if elements.is_empty() {
            break;
        }
        let Some((value, rest)) = data_object(elements) else {
            return false;
        };
        matched |= device_id(value) == Some("PNP0C50");
        elements = rest;
    }
    matched && elements.is_empty()
}

#[derive(Clone, Copy, Default)]
struct DsmGuards {
    uuid: bool,
    function: bool,
}

impl DsmGuards {
    fn combined(self, other: Self) -> Self {
        Self {
            uuid: self.uuid || other.uuid,
            function: self.function || other.function,
        }
    }
}

fn dsm_equality(left: &[u8], right: &[u8]) -> Option<(bool, DsmGuards)> {
    match (left, right) {
        ([0x68], [0x11, ..]) | ([0x11, ..], [0x68]) => {
            let uuid = if left == [0x68] { right } else { left };
            let (uuid, _) = buffer(uuid)?;
            let matched = uuid == I2C_HID_DSM_UUID;
            Some((
                matched,
                DsmGuards {
                    uuid: matched,
                    function: false,
                },
            ))
        }
        ([arg @ (0x69 | 0x6A)], value) | (value, [arg @ (0x69 | 0x6A)]) => {
            let (value, []) = integer(value)? else {
                return None;
            };
            let matched = value == 1;
            Some((
                matched,
                DsmGuards {
                    uuid: false,
                    function: matched && *arg == 0x6A,
                },
            ))
        }
        _ => None,
    }
}

fn dsm_predicate(bytes: &[u8], depth: usize) -> Option<(bool, DsmGuards, &[u8])> {
    if depth >= MAX_DSM_DEPTH {
        return None;
    }
    match bytes {
        [0x93, terms @ ..] => {
            let tail = aml_term_arg(terms)?;
            let rest = aml_term_arg(tail)?;
            let left = &terms[..terms.len() - tail.len()];
            let right = &tail[..tail.len() - rest.len()];
            let (matched, guards) = dsm_equality(left, right)?;
            Some((matched, guards, rest))
        }
        [0x90, terms @ ..] => {
            let (left, left_guards, tail) = dsm_predicate(terms, depth + 1)?;
            let (right, right_guards, rest) = dsm_predicate(tail, depth + 1)?;
            Some((left && right, left_guards.combined(right_guards), rest))
        }
        _ => None,
    }
}

enum DsmFlow {
    Continue,
    Return(u16),
}

// Evaluate only simple _DSM dispatch at HID-over-I2C revision 1, function 1.
// A return must be guarded by matching UUID and function comparisons.
fn dsm_dispatch(mut terms: &[u8], guards: DsmGuards, depth: usize) -> Option<DsmFlow> {
    if depth >= MAX_DSM_DEPTH {
        return None;
    }
    while let Some((&opcode, tail)) = terms.split_first() {
        terms = match opcode {
            0xA0 => {
                let (if_body, rest) = package(tail)?;
                let (matches, condition, if_terms) = dsm_predicate(if_body, 0)?;
                let (else_terms, rest) = match rest.strip_prefix(&[0xA1]) {
                    Some(tail) => package(tail)?,
                    None => (&[][..], rest),
                };
                let (body, branch_guards) = if matches {
                    (if_terms, guards.combined(condition))
                } else {
                    (else_terms, guards)
                };
                if let result @ DsmFlow::Return(_) = dsm_dispatch(body, branch_guards, depth + 1)? {
                    return Some(result);
                }
                rest
            }
            0xA3 => tail,
            0xA4 if guards.uuid && guards.function => {
                let (value, _) = integer(tail)?;
                let register = u16::try_from(value).ok()?;
                return Some(DsmFlow::Return(register));
            }
            _ => return None,
        };
    }
    Some(DsmFlow::Continue)
}

fn hid_descriptor_register(object: Object<'_>) -> Option<u16> {
    let Object::Method { flags, body } = object else {
        return None;
    };
    if flags & 7 != 4 {
        return None;
    }
    match dsm_dispatch(body, DsmGuards::default(), 0)? {
        DsmFlow::Return(register) => Some(register),
        DsmFlow::Continue => None,
    }
}

fn resource_descriptor(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
    let tag = *bytes.first()?;
    let len = if tag & 0x80 == 0 {
        1 + (tag & 7) as usize
    } else {
        3 + le_u16(bytes.get(1..)?)? as usize
    };
    bytes.split_at_checked(len)
}

fn resource_template(value: &[u8]) -> Option<&[u8]> {
    let (bytes, []) = buffer(value)? else {
        return None;
    };
    let mut cursor = bytes;
    loop {
        let (entry, rest) = resource_descriptor(cursor)?;
        if entry[0] >> 3 == 0x0F {
            let [0x79, checksum] = entry else { return None };
            if !rest.is_empty()
                || (*checksum != 0 && bytes.iter().copied().fold(0u8, u8::wrapping_add) != 0)
            {
                return None;
            }
            return Some(&bytes[..bytes.len() - 2]);
        }
        cursor = rest;
    }
}

fn path_segment(segment: &str) -> Option<NameSeg> {
    if segment.is_empty() || segment.len() > 4 || !valid_name_segment(segment.as_bytes()) {
        return None;
    }
    let mut name = [b'_'; 4];
    name[..segment.len()].copy_from_slice(segment.as_bytes());
    Some(name)
}

fn resource_source(bytes: &[u8]) -> Option<&str> {
    let source = core::str::from_utf8(bytes.strip_suffix(&[0])?).ok()?;
    let relative = source
        .strip_prefix('\\')
        .unwrap_or_else(|| source.trim_start_matches('^'));
    relative
        .split('.')
        .all(|seg| path_segment(seg).is_some())
        .then_some(source)
}

fn i2c_serial_bus(entry: &[u8]) -> Option<(u16, u32, &str)> {
    // I2cSerialBus and I2cSerialBusV2 on a seven-bit, controller-initiated bus.
    if entry.len() < 20
        || entry[0] != 0x8E
        || !matches!(entry[3], 1 | 2)
        || entry[4] != 0
        || entry[5] != 1
        || entry[6] & 3 != 2
        || le_u16(&entry[7..])? != 0
        || entry[9] != 1
    {
        return None;
    }
    let type_data_len = le_u16(&entry[10..])? as usize;
    if type_data_len < 6 {
        return None;
    }
    let speed_hz = le_u32(&entry[12..])?;
    let address = le_u16(&entry[16..])?;
    if !(0x08..=0x77).contains(&address) || !(1..=3_400_000).contains(&speed_hz) {
        return None;
    }
    let source = resource_source(entry.get(12 + type_data_len..)?)?;
    Some((address, speed_hz, source))
}

fn fixed_mmio(entry: &[u8]) -> Option<(u64, u32)> {
    if entry.len() != 12 || entry[0] != 0x86 || entry[3] != 1 {
        return None;
    }
    let base = le_u32(&entry[4..])? as u64;
    let size = le_u32(&entry[8..])?;
    (base >= 0xF000_0000
        && base & 0xFFF == 0
        && size >= 0x1000
        && base + u64::from(size) <= 1u64 << 32)
        .then_some((base, size))
}

fn amd_mmio(crs: Object<'_>, kind: AmdController) -> Option<ControllerBinding> {
    let mut descriptors = resource_template(crs.value()?)?;
    let mut memory = None;
    while let Some((entry, rest)) = resource_descriptor(descriptors) {
        match entry[0] {
            0x86 if memory.is_none() => memory = Some(fixed_mmio(entry)?),
            0x81 | 0x85 | 0x86 => return None,
            0x87 | 0x88 | 0x8A | 0x8B if *entry.get(3)? == 0 => return None,
            _ => {}
        }
        descriptors = rest;
    }
    let (base, length) = memory?;
    Some(ControllerBinding::AmdMmio { kind, base, length })
}

fn collect_device<'a>(
    device: &NamespaceDevice<'a>,
    namespace: &Namespace<'a>,
    out: &mut AmlI2cDiscovery,
) {
    let hid = namespace
        .property(device, |properties| properties.hid)
        .and_then(Object::value)
        .and_then(device_id);
    let hid_compatible = hid == Some("PNP0C50")
        || namespace
            .property(device, |properties| properties.cid)
            .and_then(Object::value)
            .is_some_and(has_hid_cid);
    let hid_desc_reg = namespace
        .property(device, |properties| properties.dsm)
        .and_then(hid_descriptor_register);
    // A verified HID-over-I2C UUID/function identifies OEM IDs such as CUST0001.
    if !(hid_compatible || (hid.is_some() && hid_desc_reg.is_some())) {
        return;
    }
    let Some(mut descriptors) = namespace
        .property(device, |properties| properties.crs)
        .and_then(Object::value)
        .and_then(resource_template)
    else {
        return;
    };
    let mut connections = 0;
    let mut connection = None;
    while let Some((entry, rest)) = resource_descriptor(descriptors) {
        if entry[0] == 0x8E && entry.get(5) == Some(&1) {
            connections += 1;
            connection = i2c_serial_bus(entry);
        }
        descriptors = rest;
    }
    if let (1, Some((slave_addr, speed_hz, source))) = (connections, connection) {
        let controller = device
            .path
            .as_deref()
            .filter(|path| namespace.unique_device(path).is_some() && namespace.path_enabled(path))
            .and_then(|_| controller_binding(source, namespace));
        let candidate = I2cHidAcpiCandidate {
            slave_addr,
            speed_hz,
            hid_desc_reg,
            controller,
            resource_source: String::from(source),
            device_id: String::from(hid.unwrap_or("PNP0C50")),
        };
        if !out.hid_candidates.contains(&candidate) {
            out.hid_candidates.push(candidate);
        }
    }
}

fn object_integer(object: Object<'_>) -> Option<u64> {
    let (value, []) = integer(object.value()?)? else {
        return None;
    };
    Some(value)
}

fn zero_bus_range(entry: &[u8]) -> Option<bool> {
    let (offset, width) = match entry[0] {
        0x88 => (6, 2), // Word Address Space
        0x87 => (6, 4), // DWord Address Space
        0x8A => (6, 8), // QWord Address Space
        0x8B => (8, 8), // Extended Address Space
        _ => return Some(true),
    };
    if *entry.get(3)? != 2 {
        return Some(true);
    }
    let fields = entry.get(offset..offset + width * 5)?;
    let field = |index: usize| {
        let mut padded = [0; 8];
        padded[..width].copy_from_slice(&fields[index * width..(index + 1) * width]);
        u64::from_le_bytes(padded)
    };
    let (min, max, translation, length) = (field(1), field(2), field(3), field(4));
    Some(min == 0 && max <= u8::MAX as u64 && translation == 0 && length == max + 1)
}

fn root_resources_start_at_zero(crs: Object<'_>) -> Option<bool> {
    let mut descriptors = resource_template(crs.value()?)?;
    while let Some((entry, rest)) = resource_descriptor(descriptors) {
        if !zero_bus_range(entry)? {
            return Some(false);
        }
        descriptors = rest;
    }
    Some(true)
}

fn controller_binding(source: &str, namespace: &Namespace<'_>) -> Option<ControllerBinding> {
    if namespace.unexamined_binding_terms {
        return None;
    }
    let path = source
        .strip_prefix('\\')?
        .split('.')
        .map(path_segment)
        .collect::<Option<Vec<_>>>()?;
    let controller = namespace.unique_device(&path)?;
    if !namespace.path_enabled(&path) {
        return None;
    }
    let kind = match namespace
        .property(controller, |properties| properties.hid)
        .and_then(Object::value)
        .and_then(device_id)
    {
        Some("AMD0010") => AmdController::Amd0010,
        Some("AMDI0010") => AmdController::Amdi0010,
        // The PSP shares this controller through an arbitration semaphore.
        Some("AMDI0019") => return None,
        _ => return pci_binding(&path, controller, namespace),
    };
    amd_mmio(
        namespace.property(controller, |properties| properties.crs)?,
        kind,
    )
}

fn pci_binding<'a>(
    path: &[NameSeg],
    controller: &NamespaceDevice<'a>,
    namespace: &Namespace<'a>,
) -> Option<ControllerBinding> {
    let (_, root_path) = path.split_last()?;
    let adr = u32::try_from(object_integer(
        namespace.property(controller, |properties| properties.adr)?,
    )?)
    .ok()?;
    if adr >> 16 > 31 || adr & 0xFFFF > 7 {
        return None;
    }
    let root = namespace.unique_device(root_path)?;
    let hid = device_id(
        namespace
            .property(root, |properties| properties.hid)?
            .value()?,
    )?;
    let seg = namespace.property(root, |properties| properties.seg);
    let bbn = namespace.property(root, |properties| properties.bbn);
    let crs = namespace.property(root, |properties| properties.crs);
    (matches!(hid, "PNP0A03" | "PNP0A08")
        && seg.is_none_or(|seg| object_integer(seg) == Some(0))
        && bbn.is_none_or(|bbn| object_integer(bbn) == Some(0))
        && crs.is_none_or(|crs| root_resources_start_at_zero(crs) == Some(true)))
    .then_some(ControllerBinding::Pci((0, (adr >> 16) as u8, adr as u8)))
}

/// Discover devices from complete firmware DSDT and SSDT tables. The ACPI
/// table reader checks each checksum before handing it to this scanner.
pub fn scan_aml_tables(tables: &[Vec<u8>]) -> AmlI2cDiscovery {
    let mut namespace = Namespace::default();
    for table in tables {
        if !matches!(table.get(..4), Some(b"DSDT" | b"SSDT"))
            || table.get(4..).and_then(le_u32).map(|len| len as usize) != Some(table.len())
        {
            continue;
        }
        if let Some(aml) = table.get(ACPI_HEADER_LEN..) {
            let _ = walk_namespace(aml, Some(&[]), 0, &mut namespace);
        }
    }
    let mut discovery = AmlI2cDiscovery::default();
    for device in &namespace.devices {
        collect_device(device, &namespace, &mut discovery);
    }
    discovery
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn conditional_root_property_prevents_static_pci_binding() {
        let source = "\\_SB.PCI0.I2C1";
        let mut namespace = Namespace {
            devices: vec![
                NamespaceDevice {
                    path: Some(vec![*b"_SB_", *b"PCI0"]),
                    properties: Properties {
                        hid: Some(Object::Value(&[0x0C, 0x41, 0xD0, 0x0A, 0x08])),
                        ..Properties::default()
                    },
                },
                NamespaceDevice {
                    path: Some(vec![*b"_SB_", *b"PCI0", *b"I2C1"]),
                    properties: Properties {
                        adr: Some(Object::Value(&[0x0C, 1, 0, 0x15, 0])),
                        ..Properties::default()
                    },
                },
            ],
            ..Namespace::default()
        };
        assert_eq!(
            controller_binding(source, &namespace),
            Some(ControllerBinding::Pci((0, 21, 1)))
        );

        // If (One) { Name (\\_SB.PCI0._SEG, One) }
        let terms = b"\xA0\x13\x01\x08\\\x2F\x03_SB_PCI0_SEG\x01";
        assert!(walk_namespace(terms, Some(&[]), 0, &mut namespace).is_some());
        assert_eq!(controller_binding(source, &namespace), None);
    }

    #[test]
    fn disabled_device_ancestor_prevents_static_binding() {
        let parent_path = vec![*b"_SB_", *b"EC00"];
        let mut namespace = Namespace {
            devices: vec![NamespaceDevice {
                path: Some(parent_path.clone()),
                properties: Properties::default(),
            }],
            ..Namespace::default()
        };
        let mut candidate = parent_path;
        candidate.push(*b"TPAD");

        assert!(namespace.path_enabled(&candidate));
        namespace.devices[0].properties.sta = Some(Object::Value(&[0]));
        assert!(!namespace.path_enabled(&candidate));
    }
}
