//! Shared read-only generation/slot checker. The admitted partition reader
//! supplies exact relative sectors; no device lookup, mount, or write here.
use super::{bitmap::bit_get, crc32, extents_overlap, DunitFsError, Geometry, Node,
    Version, BACKUP_SB, BLOCK_SIZE, MAX_EXTENTS, NODE_CRC_OFFSET, NODE_SIZE,
    PRIMARY_SB, wire::{decode_node, get_u32, SuperBlock}};
use alloc::vec::Vec;
type Result<T> = core::result::Result<T, DunitFsError>;

pub(super) fn reserve_slot(slot: &mut Vec<u8>, geom: &Geometry) -> Result<()> {
    let bytes = geom.slot_bytes();
    if slot.len() < bytes {
        slot.try_reserve_exact(bytes - slot.len())
            .map_err(|_| DunitFsError::OutOfMemory)?;
    }
    slot.resize(bytes, 0);
    Ok(())
}

pub(super) fn read_superblocks(
    blocks: u64,
    read: &mut impl FnMut(u64, &mut [u8]) -> Result<()>,
) -> Result<[Option<SuperBlock>; 2]> {
    if blocks < super::FIRST_SLOT_START { return Err(DunitFsError::PartitionTooSmall); }
    let mut raw = [0; BLOCK_SIZE];
    let mut v3_seen = false;
    let headers = [PRIMARY_SB, BACKUP_SB].map(|lba| {
        read(lba, &mut raw).ok()?;
        v3_seen |= &raw[..8] == Version::V3.magic();
        SuperBlock::decode(&raw, blocks)
    });
    if v3_seen && headers.iter().flatten().any(|sb| sb.geom.version != Version::V3) {
        return Err(DunitFsError::CorruptMetadata);
    }
    if let [Some(a), Some(b)] = headers {
        if a.geom.version == Version::V3 && !a.same_publication(b) {
            let (older, newer) = if a.generation < b.generation { (a, b) } else { (b, a) };
            // Only the two checkpoints of one interrupted publication may
            // advertise different slots. Ambiguous histories stay rejected.
            if older.active_slot == newer.active_slot
                || older.generation.checked_add(1) != Some(newer.generation)
            {
                return Err(DunitFsError::CorruptMetadata);
            }
        }
    }
    Ok(headers)
}

pub(super) fn newest_first(superblocks: [Option<SuperBlock>; 2]) -> impl Iterator<Item = (u64, SuperBlock)> {
    let [primary, backup] = superblocks;
    let mut copies = [(PRIMARY_SB, primary), (BACKUP_SB, backup)];
    if backup.map(|sb| sb.generation) > primary.map(|sb| sb.generation) {
        copies.swap(0, 1);
    }
    copies
        .into_iter()
        .filter_map(|(lba, header)| header.map(|sb| (lba, sb)))
}

pub(super) fn read_verified_slot(
    sb: SuperBlock,
    slot: &mut [u8],
    read: &mut impl FnMut(u64, &mut [u8]) -> Result<()>,
) -> bool {
    read(sb.geom.slot_start(sb.active_slot), slot).is_ok() && crc32(slot) == sb.slot_crc
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum FsckVerdict {
    Clean,
    Degraded,
    #[default]
    Unrecoverable,
}

impl FsckVerdict {
    #[cfg(all(target_arch = "x86_64", feature = "boot-smoke-tests"))]
    fn as_str(self) -> &'static str {
        match self {
            Self::Clean => "clean",
            Self::Degraded => "degraded",
            Self::Unrecoverable => "unrecoverable",
        }
    }

    pub fn code(self) -> u32 {
        match self {
            Self::Clean => 0,
            Self::Degraded => 1,
            Self::Unrecoverable => 2,
        }
    }
}

#[derive(Clone, Copy, Default)]
pub struct FsckReport {
    pub primary_ok: bool,
    pub backup_ok: bool,
    pub slot_crc_ok: bool,
    pub generation: u64,
    pub nodes_total: u32,
    pub nodes_ok: u32,
    pub nodes_corrupt: u32,
    pub duplicate_paths: u32,
    pub extent_errors: u32,
    pub bitmap_errors: u32,
    pub verdict: FsckVerdict,
}

impl FsckReport {
    pub(super) fn is_clean(&self) -> bool {
        self.nodes_corrupt == 0 && self.extent_errors == 0 && self.duplicate_paths == 0
    }

    #[cfg(all(target_arch = "x86_64", feature = "boot-smoke-tests"))]
    pub fn emit(&self) {
        crate::serial_write(&alloc::format!(
            "[FSCK] verdict={} gen={} nodes={}/{} corrupt={} dup={} extent_err={} bitmap_err={} primary={} backup={} slot_crc={}\r\n",
            self.verdict.as_str(),
            self.generation,
            self.nodes_ok,
            self.nodes_total,
            self.nodes_corrupt,
            self.duplicate_paths,
            self.extent_errors,
            self.bitmap_errors,
            self.primary_ok as u8,
            self.backup_ok as u8,
            self.slot_crc_ok as u8,
        ));
    }
}

pub(super) fn reserve_nodes(geom: &Geometry) -> Result<Vec<Option<Node>>> {
    let count = geom.version.nodes();
    let mut nodes = Vec::new();
    nodes.try_reserve_exact(count).map_err(|_| DunitFsError::OutOfMemory)?;
    nodes.resize_with(count, || None);
    Ok(nodes)
}

pub(super) fn scan_nodes(slot: &[u8], geom: &Geometry, nodes: &mut [Option<Node>]) -> Result<FsckReport> {
    nodes.fill_with(|| None);
    let mut report = FsckReport::default();
    let table = &slot[geom.bitmap_len()..];
    for (index, entry) in table.chunks_exact(NODE_SIZE).enumerate() {
        if entry[0] == 0 {
            continue;
        }
        report.nodes_total += 1;
        if get_u32(entry, NODE_CRC_OFFSET) != crc32(&entry[..NODE_CRC_OFFSET]) {
            report.nodes_corrupt += 1;
            continue;
        }
        let node = match decode_node(entry, geom) {
            Ok(node) => node,
            Err(DunitFsError::CorruptMetadata) => {
                report.nodes_corrupt += 1;
                continue;
            }
            Err(error) => return Err(error),
        };
        for previous in nodes[..index].iter().flatten() {
            if node.path == previous.path {
                report.duplicate_paths += 1;
            }
            if geom.version == Version::V2 && extents_overlap(&node, previous) {
                report.extent_errors += 1;
            }
        }
        nodes[index] = Some(node);
        report.nodes_ok += 1;
    }
    if geom.version == Version::V3 {
        for node in nodes.iter().flatten() {
            if let Some((parent, _)) = node.path.rsplit_once('/') {
                if !nodes.iter().flatten().any(|candidate| {
                    candidate.file_type == super::FileType::Directory && candidate.path == parent
                }) {
                    report.nodes_corrupt += 1;
                    report.nodes_ok -= 1;
                }
            }
        }
        let ranges = sorted_extents(nodes, geom)?;
        let mut end = geom.data_start;
        for (start, next) in ranges {
            if start < end {
                report.extent_errors += 1;
            }
            end = end.max(next);
        }
    }
    Ok(report)
}

#[cfg(target_arch = "x86_64")]
fn required_live_allocation(bitmap: &[u8], geom: &Geometry, nodes: &[Option<Node>]) -> Option<u64> {
    if !allocated_range(bitmap, 0, geom.data_start) {
        return None;
    }
    let mut expected = geom.data_start;
    for node in nodes.iter().flatten() {
        let extents = &node.extents[..node.extent_count];
        for (index, &(start, len)) in extents.iter().enumerate() {
            let end = start + len; // a decoded extent fits in the partition
            // scan_nodes checks overlap across distinct nodes; also check
            // duplicate physical blocks within one file's extent list.
            if extents[..index].iter().any(|&(first, blocks)| first < end && start < first + blocks)
                || !allocated_range(bitmap, start, end)
            {
                return None;
            }
            expected += len;
        }
    }
    Some(expected)
}

/// Legacy v2 permits additional allocated blocks, but never a writable
/// mount with a live extent marked free or a self-overlapping extent list.
/// The caller has already checked cross-node overlap with scan_nodes.
#[cfg(target_arch = "x86_64")]
pub(super) fn safe_legacy_allocation(bitmap: &[u8], geom: &Geometry, nodes: &[Option<Node>]) -> bool {
    required_live_allocation(bitmap, geom, nodes).is_some()
}

#[cfg(target_arch = "x86_64")]
pub(super) fn exact_live_allocation(bitmap: &[u8], geom: &Geometry, nodes: &[Option<Node>]) -> bool {
    let Some(expected) = required_live_allocation(bitmap, geom, nodes) else { return false; };
    // All required bits are set with no overlap. An exact population count
    // excludes unreferenced allocations without allocating a second bitmap.
    // The padding beyond total_blocks does not describe any disk sector.
    let bytes = (geom.total_blocks / 8) as usize;
    let tail = geom.total_blocks % 8;
    let actual = bitmap[..bytes].iter().map(|b| u64::from(b.count_ones())).sum::<u64>()
        + if tail == 0 { 0 } else { u64::from((bitmap[bytes] & ((1 << tail) - 1)).count_ones()) };
    actual == expected
}

#[cfg(target_arch = "x86_64")]
fn allocated_range(bitmap: &[u8], start: u64, end: u64) -> bool {
    let aligned_start = start.saturating_add((8 - start % 8) % 8).min(end);
    let aligned_end = end - end % 8;
    if aligned_start >= aligned_end {
        return (start..end).all(|block| bit_get(bitmap, block));
    }
    let bytes = (aligned_start / 8) as usize..(aligned_end / 8) as usize;
    (start..aligned_start).all(|block| bit_get(bitmap, block))
        && bitmap[bytes].iter().all(|&byte| byte == u8::MAX)
        && (aligned_end..end).all(|block| bit_get(bitmap, block))
}

fn sorted_extents(nodes: &[Option<Node>], geom: &Geometry) -> Result<Vec<(u64, u64)>> {
    let count = nodes.iter().flatten().map(|node| node.extent_count).sum::<usize>();
    debug_assert!(count <= geom.version.nodes() * MAX_EXTENTS);
    let mut ranges = Vec::new();
    ranges.try_reserve_exact(count).map_err(|_| DunitFsError::OutOfMemory)?;
    for node in nodes.iter().flatten() {
        for &(start, len) in &node.extents[..node.extent_count] {
            ranges.push((start, start + len));
        }
    }
    ranges.sort_unstable();
    Ok(ranges)
}

fn bitmap_errors(bitmap: &[u8], nodes: &[Option<Node>], geom: &Geometry) -> Result<u32> {
    let ranges = sorted_extents(nodes, geom)?;
    let mut covered_end = 0;
    let mut missing = 0;
    let mut required = 0;
    let reserved = (0, geom.data_start);
    let reserved = (geom.version == Version::V3).then_some(reserved);
    // Compare the union, even if a corrupt record names the same block twice.
    for (start, end) in reserved.into_iter().chain(ranges) {
        let first = start.max(covered_end);
        if first < end {
            required += end - first;
            missing += end - first - set_bits(bitmap, first, end);
        }
        covered_end = covered_end.max(end);
    }
    let errors = if geom.version == Version::V3 {
        // Count missing required bits and nonreferenced live bits (but not
        // padding bits that describe no sector).
        let unexpected = set_bits(bitmap, 0, geom.total_blocks) - (required - missing);
        missing + unexpected
    } else {
        missing
    };
    Ok(u32::try_from(errors).unwrap_or(u32::MAX))
}

fn set_bits(bitmap: &[u8], start: u64, end: u64) -> u64 {
    let aligned_start = start.div_ceil(8) * 8;
    let aligned_end = end / 8 * 8;
    let count_partial = |first, last| (first..last).filter(|&bit| bit_get(bitmap, bit)).count() as u64;
    if aligned_start >= aligned_end {
        return count_partial(start, end);
    }
    count_partial(start, aligned_start)
        + bitmap[(aligned_start / 8) as usize..(aligned_end / 8) as usize]
            .iter().map(|b| u64::from(b.count_ones())).sum::<u64>()
        + count_partial(aligned_end, end)
}

pub(super) fn check_generations(
    partition_blocks: u64,
    slot: &mut Vec<u8>,
    read: &mut impl FnMut(u64, &mut [u8]) -> Result<()>,
) -> Result<FsckReport> {
    let headers = match read_superblocks(partition_blocks, read) {
        Ok(headers) => headers,
        Err(DunitFsError::CorruptMetadata | DunitFsError::PartitionTooSmall | DunitFsError::InvalidBlockSize) => {
            return Ok(FsckReport::default());
        }
        Err(error) => return Err(error),
    };
    let mut result = FsckReport {
        primary_ok: headers[0].is_some(),
        backup_ok: headers[1].is_some(),
        ..FsckReport::default()
    };
    let Some((_, newest)) = newest_first(headers).next() else { return Ok(result) };
    let geom = newest.geom;
    reserve_slot(slot, &geom)?;
    let mut nodes = reserve_nodes(&geom)?;
    let v3 = geom.version == Version::V3;
    let mut incomplete = v3 && match headers {
        [Some(a), Some(b)] => !a.same_publication(b),
        _ => true,
    };
    let mut check_mirror = None;
    for (_, sb) in newest_first(headers) {
        if check_mirror.is_some_and(|prev| sb.same_publication(prev)) {
            continue;
        }
        check_mirror = Some(sb);
        if !read_verified_slot(sb, slot, read) {
            incomplete = true;
            continue;
        }
        let mut report = scan_nodes(slot, &geom, &mut nodes)?;
        report.bitmap_errors = bitmap_errors(&slot[..geom.bitmap_len()], &nodes, &geom)?;
        let clean = report.is_clean() && (!v3 || report.bitmap_errors == 0);
        incomplete |= !clean;
        if !result.slot_crc_ok || (clean && result.verdict != FsckVerdict::Clean) {
            report.primary_ok = result.primary_ok;
            report.backup_ok = result.backup_ok;
            report.slot_crc_ok = true;
            report.generation = sb.generation;
            report.verdict = if clean { FsckVerdict::Clean } else { FsckVerdict::Degraded };
            result = report;
        }
        if clean && !v3 {
            break;
        }
    }
    if v3 && incomplete && result.verdict == FsckVerdict::Clean {
        result.verdict = FsckVerdict::Degraded;
    }
    Ok(result)
}
