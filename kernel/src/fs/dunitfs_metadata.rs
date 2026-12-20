//! DunitFS v2 slot I/O, generation selection and integrity checks.

use super::{
    bit_get, crc32, decode_node, encode_node, extents_overlap, get_u32, io, is_mounted, mark_used,
    read_partition_block, validate_geometry, write_partition_block, BlockDeviceInfo, DunitFs,
    DunitFsError, Geometry, Node, SuperBlock, BACKUP_SB, BLOCK_SIZE, MAX_EXTENTS, MAX_NODES,
    NODE_CRC_OFFSET, NODE_SIZE, PRIMARY_SB,
};
use crate::fs::vfs::{Result as VfsResult, VfsError};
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

/// Reserve the entire slot before the installer can replace the target's GPT.
pub(crate) struct PreparedFormat {
    device: BlockDeviceInfo,
    partition_start: u64,
    geom: Geometry,
    slot: Vec<u8>,
}

impl PreparedFormat {
    pub(crate) fn new(
        device: BlockDeviceInfo,
        partition_start: u64,
        partition_blocks: u64,
    ) -> Result<Self> {
        if is_mounted() {
            return Err(DunitFsError::AlreadyMounted);
        }
        let geom = Geometry::derive(partition_blocks);
        validate_geometry(device, partition_start, partition_blocks, &geom)?;
        let mut slot = Vec::new();
        reserve_slot(&mut slot, &geom)?;
        Ok(Self {
            device,
            partition_start,
            geom,
            slot,
        })
    }

    pub(crate) fn write(&mut self) -> Result<()> {
        let Self {
            device,
            partition_start,
            geom,
            slot,
        } = self;
        // Invalidate both superblocks, write the spare slot as zeroes, and
        // publish the initialized slot only after its complete image lands.
        io::write_partition_blocks(
            *device,
            *partition_start,
            geom.total_blocks,
            PRIMARY_SB,
            &[0; 2 * BLOCK_SIZE],
        )?;
        slot.fill(0);
        write_slot(*device, *partition_start, geom, 1, slot)?;
        mark_used(&mut slot[..geom.bitmap_len()], 0, geom.data_start);
        write_slot(*device, *partition_start, geom, 0, slot)?;

        let sb = SuperBlock {
            generation: 1,
            active_slot: 0,
            slot_crc: crc32(slot),
            geom: *geom,
        };
        let mut block = [0u8; BLOCK_SIZE];
        sb.encode(&mut block);
        write_partition_block(
            *device,
            *partition_start,
            geom.total_blocks,
            PRIMARY_SB,
            &block,
        )?;
        write_partition_block(
            *device,
            *partition_start,
            geom.total_blocks,
            BACKUP_SB,
            &block,
        )?;
        Ok(())
    }

    pub(crate) fn fsck(&mut self) -> Result<FsckReport> {
        check_generations(
            self.device,
            self.partition_start,
            &self.geom,
            &mut self.slot,
        )
    }
}

pub fn format(device: BlockDeviceInfo, partition_start: u64, partition_blocks: u64) -> Result<()> {
    PreparedFormat::new(device, partition_start, partition_blocks)?.write()
}

fn read_superblocks(
    device: BlockDeviceInfo,
    start: u64,
    geom: &Geometry,
) -> [Option<SuperBlock>; 2] {
    let mut block = [0u8; BLOCK_SIZE];
    [PRIMARY_SB, BACKUP_SB].map(|lba| {
        read_partition_block(device, start, geom.total_blocks, lba, &mut block).ok()?;
        SuperBlock::decode(&block, geom)
    })
}

fn newest_first(superblocks: [Option<SuperBlock>; 2]) -> impl Iterator<Item = (u64, SuperBlock)> {
    let [primary, backup] = superblocks;
    let mut copies = [(PRIMARY_SB, primary), (BACKUP_SB, backup)];
    if backup.map(|sb| sb.generation) > primary.map(|sb| sb.generation) {
        copies.swap(0, 1);
    }
    copies
        .into_iter()
        .filter_map(|(lba, header)| header.map(|sb| (lba, sb)))
}

fn read_verified_slot(
    device: BlockDeviceInfo,
    start: u64,
    sb: SuperBlock,
    slot: &mut [u8],
) -> bool {
    read_slot(device, start, &sb.geom, sb.active_slot, slot).is_ok() && crc32(slot) == sb.slot_crc
}

pub(super) fn read_slot(
    device: BlockDeviceInfo,
    start: u64,
    geom: &Geometry,
    slot: u32,
    image: &mut [u8],
) -> Result<()> {
    io::read_partition_blocks(
        device,
        start,
        geom.total_blocks,
        geom.slot_start(slot),
        image,
    )
}

pub(super) fn write_slot(
    device: BlockDeviceInfo,
    start: u64,
    geom: &Geometry,
    slot: u32,
    image: &[u8],
) -> Result<()> {
    io::write_partition_blocks(
        device,
        start,
        geom.total_blocks,
        geom.slot_start(slot),
        image,
    )
}

impl DunitFs {
    /// Check the exact allocation map of the generation that would become
    /// writable. The legacy loader and fsck reporting retain their policy.
    pub(crate) fn load_installed_data(
        device: BlockDeviceInfo,
        partition_start: u64,
        partition_blocks: u64,
    ) -> Result<Self> {
        let fs = Self::load(device, partition_start, partition_blocks)?;
        if fs.read_only {
            return Err(DunitFsError::CorruptMetadata);
        }
        let bitmap = &fs.slot_image[..fs.geom.bitmap_len()];
        if !exact_live_allocation(bitmap, &fs.geom, &fs.nodes) {
            return Err(DunitFsError::InvalidAllocationBitmap);
        }
        Ok(fs)
    }

    pub(super) fn load(
        device: BlockDeviceInfo,
        partition_start: u64,
        partition_blocks: u64,
    ) -> Result<Self> {
        let geom = Geometry::derive(partition_blocks);
        validate_geometry(device, partition_start, partition_blocks, &geom)?;
        let superblocks = read_superblocks(device, partition_start, &geom);
        let mut candidates = newest_first(superblocks).peekable();
        if candidates.peek().is_none() {
            return Err(DunitFsError::InvalidSuperblock);
        }
        let mut slot = Vec::new();
        reserve_slot(&mut slot, &geom)?;

        // Test each generation in place. The selected slot becomes the mounted
        // image, keeping its bitmap and workspace for future COW commits.
        let mut fallback = None;
        for (lba, sb) in candidates {
            if !read_verified_slot(device, partition_start, sb, &mut slot) {
                continue;
            }
            let (nodes, report) = scan_nodes(&slot, &geom)?;
            if report.is_clean() {
                // Preserve primary-first publication when the backup already
                // references the same validated slot and generation.
                let published_superblock = if superblocks[1].is_some_and(|backup| {
                    (backup.generation, backup.active_slot, backup.slot_crc)
                        == (sb.generation, sb.active_slot, sb.slot_crc)
                }) {
                    BACKUP_SB
                } else {
                    lba
                };
                return Ok(Self::from_metadata(
                    device,
                    partition_start,
                    sb,
                    published_superblock,
                    slot,
                    nodes,
                    false,
                ));
            }
            if fallback.is_none() {
                fallback = Some((lba, sb, nodes, report.nodes_corrupt));
            }
        }

        let (lba, sb, mut nodes, mut dropped) = fallback.ok_or(DunitFsError::InvalidSuperblock)?;
        drop(slot);
        // Keep the lowest-index survivor for each path or overlapping extent.
        for index in 0..MAX_NODES {
            if let Some(node) = &nodes[index] {
                if nodes[..index]
                    .iter()
                    .flatten()
                    .any(|prev| prev.path == node.path || extents_overlap(node, prev))
                {
                    nodes[index] = None;
                    dropped += 1;
                }
            }
        }
        crate::serial_write(&alloc::format!(
            "[DUNITFS] degraded read-only mount gen={} dropped={} node(s)\r\n",
            sb.generation,
            dropped,
        ));
        Ok(Self::from_metadata(
            device,
            partition_start,
            sb,
            lba,
            Vec::new(),
            nodes,
            true,
        ))
    }

    fn from_metadata(
        device: BlockDeviceInfo,
        partition_start: u64,
        sb: SuperBlock,
        published_superblock: u64,
        slot_image: Vec<u8>,
        nodes: [Option<Node>; MAX_NODES],
        read_only: bool,
    ) -> Self {
        Self {
            device,
            partition_start,
            geom: sb.geom,
            generation: sb.generation,
            active_slot: sb.active_slot,
            published_superblock,
            slot_image,
            nodes,
            handles: Vec::new(),
            next_handle: 1,
            dirty: false,
            read_only,
            cache_ids: [0; MAX_NODES],
            readahead: io::ReadAheadCache::new(),
        }
    }

    /// Write the inactive slot before publishing its CRC and generation.
    pub(super) fn commit(&mut self) -> VfsResult<()> {
        if !self.dirty {
            return Ok(());
        }
        self.ensure_writable()?;
        let new_generation = self.generation.checked_add(1).ok_or(VfsError::IoError)?;
        self.refresh_node_table();
        let inactive = 1 - self.active_slot;
        write_slot(
            self.device,
            self.partition_start,
            &self.geom,
            inactive,
            &self.slot_image,
        )
        .map_err(|_| VfsError::IoError)?;

        let sb = SuperBlock {
            generation: new_generation,
            active_slot: inactive,
            slot_crc: crc32(&self.slot_image),
            geom: self.geom,
        };
        let mut block = [0u8; BLOCK_SIZE];
        sb.encode(&mut block);

        let published = self.published_superblock;
        let first = if published == PRIMARY_SB {
            BACKUP_SB
        } else {
            PRIMARY_SB
        };
        self.write_raw(first, &block)?;

        self.active_slot = inactive;
        self.generation = new_generation;
        self.published_superblock = first;

        // A short mirror write leaves the confirmed slot and header available
        // for the next attempt. Report the write error with metadata still dirty.
        self.write_raw(published, &block)?;
        self.published_superblock = BACKUP_SB;
        self.dirty = false;
        Ok(())
    }

    pub(super) fn refresh_node_table(&mut self) {
        let table = &mut self.slot_image[self.geom.bitmap_len()..];
        // Serialization previously began with a zeroed slot. Clear retired
        // entries and padding when reusing the node-table area.
        table.fill(0);
        for (entry, node) in table.chunks_exact_mut(NODE_SIZE).zip(&self.nodes) {
            if let Some(node) = node {
                encode_node(entry, node);
            }
        }
    }
}

/// Find the first system or data partition with a Dunit type GUID.
pub fn locate_dunit_partition() -> Option<(BlockDeviceInfo, u64, u64)> {
    let mut devices = [None; 8];
    let count = crate::drivers::block::snapshot(&mut devices);
    for device in devices[..count].iter().flatten().copied() {
        let Ok(table) = crate::storage::gpt::read(device) else {
            continue;
        };
        for partition in table.partitions.iter().flatten() {
            if crate::storage::policy::classify(&partition.type_guid).is_dunitfs() {
                return Some((device, partition.first_lba, partition.blocks()));
            }
        }
    }
    None
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum FsckVerdict {
    Clean,
    Degraded,
    #[default]
    Unrecoverable,
}

impl FsckVerdict {
    #[cfg(feature = "boot-smoke-tests")]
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
    fn is_clean(&self) -> bool {
        self.nodes_corrupt == 0 && self.extent_errors == 0 && self.duplicate_paths == 0
    }

    #[cfg(feature = "boot-smoke-tests")]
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

fn scan_nodes(slot: &[u8], geom: &Geometry) -> Result<([Option<Node>; MAX_NODES], FsckReport)> {
    let mut nodes: [Option<Node>; MAX_NODES] = core::array::from_fn(|_| None);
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
            if extents_overlap(&node, previous) {
                report.extent_errors += 1;
            }
        }
        nodes[index] = Some(node);
        report.nodes_ok += 1;
    }
    Ok((nodes, report))
}

fn exact_live_allocation(bitmap: &[u8], geom: &Geometry, nodes: &[Option<Node>; MAX_NODES]) -> bool {
    if !allocated_range(bitmap, 0, geom.data_start) {
        return false;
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
                return false;
            }
            expected += len;
        }
    }

    // All required bits are set with no overlap. An exact population count
    // excludes unreferenced allocations without allocating a second bitmap.
    // The padding beyond total_blocks does not describe any disk sector.
    let bytes = (geom.total_blocks / 8) as usize;
    let tail = geom.total_blocks % 8;
    let actual = bitmap[..bytes].iter().map(|b| u64::from(b.count_ones())).sum::<u64>()
        + if tail == 0 { 0 } else { u64::from((bitmap[bytes] & ((1 << tail) - 1)).count_ones()) };
    actual == expected
}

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

fn bitmap_errors(bitmap: &[u8], nodes: &[Option<Node>; MAX_NODES]) -> u32 {
    let mut ranges = [(0, 0); MAX_NODES * MAX_EXTENTS];
    let mut count = 0;
    for node in nodes.iter().flatten() {
        for &(start, len) in &node.extents[..node.extent_count] {
            ranges[count] = (start, start + len);
            count += 1;
        }
    }
    let ranges = &mut ranges[..count];
    ranges.sort_unstable();

    // Count unset bits in the union of referenced extents. Overlapping corrupt
    // extents must not count any block twice.
    let mut covered_end = 0;
    let mut errors = 0u32;
    for &(start, end) in ranges.iter() {
        for block in start.max(covered_end)..end {
            if !bit_get(bitmap, block) {
                errors = errors.saturating_add(1);
            }
        }
        covered_end = covered_end.max(end);
    }
    errors
}

fn check_generations(
    device: BlockDeviceInfo,
    start: u64,
    geom: &Geometry,
    slot: &mut Vec<u8>,
) -> Result<FsckReport> {
    let superblocks = read_superblocks(device, start, geom);
    let mut result = FsckReport {
        primary_ok: superblocks[0].is_some(),
        backup_ok: superblocks[1].is_some(),
        ..FsckReport::default()
    };
    if !result.primary_ok && !result.backup_ok {
        return Ok(result);
    }
    reserve_slot(slot, geom)?;
    for (_, sb) in newest_first(superblocks) {
        if !read_verified_slot(device, start, sb, slot) {
            continue;
        }
        let (nodes, mut report) = scan_nodes(slot, geom)?;
        let clean = report.is_clean();
        if clean || !result.slot_crc_ok {
            report.primary_ok = result.primary_ok;
            report.backup_ok = result.backup_ok;
            report.slot_crc_ok = true;
            report.generation = sb.generation;
            report.bitmap_errors = bitmap_errors(&slot[..geom.bitmap_len()], &nodes);
            report.verdict = if clean {
                FsckVerdict::Clean
            } else {
                FsckVerdict::Degraded
            };
            result = report;
        }
        if clean {
            break;
        }
    }
    Ok(result)
}

/// Scan a partition without altering its mounted state or on-disk metadata.
pub fn fsck(
    device: BlockDeviceInfo,
    partition_start: u64,
    partition_blocks: u64,
) -> Result<FsckReport> {
    let geom = Geometry::derive(partition_blocks);
    if validate_geometry(device, partition_start, partition_blocks, &geom).is_err() {
        return Ok(FsckReport::default());
    }
    check_generations(device, partition_start, &geom, &mut Vec::new())
}
