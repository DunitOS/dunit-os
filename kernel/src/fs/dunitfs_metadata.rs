//! DunitFS slot I/O, generation selection and integrity checks.

use super::bitmap::{bit_get, mark_used};
use super::{
    crc32, extents_overlap, io, is_mounted, read_partition_block,
    validate_geometry, validate_partition, write_partition_block, BlockDeviceInfo, DunitFs,
    DunitFsError, FrozenPublication, Geometry, Node, Version, BACKUP_SB, BLOCK_SIZE, MAX_EXTENTS, NODE_CRC_OFFSET,
    NODE_SIZE, PRIMARY_SB,
    wire::{decode_node, encode_node, get_u32, SuperBlock},
};
use crate::drivers::block::{self, BlockDurability};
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
        let geom = Geometry::derive(partition_blocks, Version::V2)
            .ok_or(DunitFsError::InvalidSuperblock)?;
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
            self.geom.total_blocks,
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
    blocks: u64,
) -> Result<[Option<SuperBlock>; 2]> {
    validate_partition(device, start, blocks)?;
    let mut raw = [0; BLOCK_SIZE];
    let mut v3_seen = false;
    let headers = [PRIMARY_SB, BACKUP_SB].map(|lba| {
        read_partition_block(device, start, blocks, lba, &mut raw).ok()?;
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
    pub(crate) fn load_installed_data(
        device: BlockDeviceInfo,
        partition_start: u64,
        partition_blocks: u64,
    ) -> Result<Self> {
        let headers = read_superblocks(device, partition_start, partition_blocks)?;
        if headers.iter().flatten().any(|sb| sb.geom.version == Version::V3) {
            return Self::load_v3_data(device, partition_start, headers);
        }
        let fs = Self::load_v2(device, partition_start, headers, true)?;
        if fs.read_only {
            return Err(DunitFsError::CorruptMetadata);
        }
        Ok(fs)
    }

    /// Session System is an immutable v2 or v3 image. Require matching
    /// headers and exact metadata; do not fall back, repair, or publish.
    pub(super) fn load_session_system(
        device: BlockDeviceInfo,
        start: u64,
        blocks: u64,
    ) -> Result<Self> {
        let headers = read_superblocks(device, start, blocks)?;
        let [Some(a), Some(b)] = headers else {
            return Err(DunitFsError::InvalidSuperblock);
        };
        if !a.same_publication(b) {
            return Err(DunitFsError::CorruptMetadata);
        }
        let mut fs = match a.geom.version {
            Version::V2 => Self::load_v2(device, start, headers, true)?,
            Version::V3 => {
                // Unlike writable Data, System never needs an ordering
                // barrier, retained slot buffer, or pending mirror repair.
                let geom = a.geom;
                let mut slot = Vec::new();
                reserve_slot(&mut slot, &geom)?;
                if !read_verified_slot(device, start, a, &mut slot) {
                    return Err(DunitFsError::CorruptMetadata);
                }
                let mut nodes = reserve_nodes(&geom)?;
                if !scan_nodes(&slot, &geom, &mut nodes)?.is_clean() {
                    return Err(DunitFsError::CorruptMetadata);
                }
                if !exact_live_allocation(&slot[..geom.bitmap_len()], &geom, &nodes) {
                    return Err(DunitFsError::InvalidAllocationBitmap);
                }
                Self::from_metadata(device, start, a, PRIMARY_SB, Vec::new(), nodes, true)
            }
        };
        for node in fs.nodes.iter().flatten() {
            if !super::canonical_path(&node.path) || !fs.parent_exists(&node.path) {
                return Err(DunitFsError::CorruptMetadata);
            }
        }
        fs.read_only = true;
        fs.slot_image = Vec::new();
        Ok(fs)
    }

    /// Legacy auto-mount and the legacy installed mirror stay v2.
    pub(super) fn load(
        device: BlockDeviceInfo,
        partition_start: u64,
        partition_blocks: u64,
    ) -> Result<Self> {
        let headers = read_superblocks(device, partition_start, partition_blocks)?;
        Self::load_v2(device, partition_start, headers, false)
    }

    fn load_v2(
        device: BlockDeviceInfo,
        partition_start: u64,
        headers: [Option<SuperBlock>; 2],
        installed_data: bool,
    ) -> Result<Self> {
        let (_, newest) = newest_first(headers).next().ok_or(DunitFsError::InvalidSuperblock)?;
        let geom = newest.geom;
        if geom.version != Version::V2 {
            return Err(DunitFsError::InvalidSuperblock);
        }
        let mut slot = Vec::new();
        reserve_slot(&mut slot, &geom)?;
        let mut nodes = reserve_nodes(&geom)?;

        let mut fallback = None;
        for (lba, sb) in newest_first(headers) {
            if !read_verified_slot(device, partition_start, sb, &mut slot) {
                if installed_data {
                    return Err(DunitFsError::CorruptMetadata);
                }
                continue;
            }
            let report = scan_nodes(&slot, &geom, &mut nodes)?;
            if report.is_clean() {
                if installed_data && !exact_live_allocation(&slot[..geom.bitmap_len()], &geom, &nodes) {
                    return Err(DunitFsError::InvalidAllocationBitmap);
                }
                let published = publication_lba(headers, lba, sb);
                return Ok(Self::from_metadata(device, partition_start, sb, published, slot, nodes, false));
            }
            if installed_data {
                return Err(DunitFsError::CorruptMetadata);
            }
            fallback.get_or_insert((lba, sb));
        }

        // Re-decode the candidate only when needed rather than retaining a
        // second decoded table alongside the working one.
        let (lba, sb) = fallback.ok_or(DunitFsError::InvalidSuperblock)?;
        if !read_verified_slot(device, partition_start, sb, &mut slot) {
            return Err(DunitFsError::CorruptMetadata);
        }
        let mut dropped = scan_nodes(&slot, &geom, &mut nodes)?.nodes_corrupt;
        drop(slot);
        // Keep the lowest-index survivor for each path or overlapping extent.
        for index in 0..nodes.len() {
            if let Some(node) = &nodes[index] {
                if nodes[..index].iter().flatten().any(|prev| {
                    prev.path == node.path || extents_overlap(node, prev)
                }) {
                    nodes[index] = None;
                    dropped += 1;
                }
            }
        }
        crate::serial_write(&alloc::format!(
            "[DUNITFS] degraded read-only mount gen={} dropped={} node(s)\r\n",
            sb.generation, dropped,
        ));
        Ok(Self::from_metadata(
            device, partition_start, sb, lba, Vec::new(), nodes, true,
        ))
    }

    fn load_v3_data(
        device: BlockDeviceInfo,
        start: u64,
        headers: [Option<SuperBlock>; 2],
    ) -> Result<Self> {
        let mut candidates = newest_first(headers);
        let (lba, newest) = candidates.next().ok_or(DunitFsError::InvalidSuperblock)?;
        let (_, alternate) = candidates.next().ok_or(DunitFsError::CorruptMetadata)?;
        let geom = newest.geom;
        match block::durability(device.name).map_err(|_| DunitFsError::Io)? {
            BlockDurability::Unknown => return Err(DunitFsError::UnsupportedOrdering),
            BlockDurability::OnWrite | BlockDurability::Explicit => {}
        }
        let mut slot = Vec::new();
        reserve_slot(&mut slot, &geom)?;
        let mut nodes = reserve_nodes(&geom)?;

        // A bad advertised generation is a recovery condition, not permission
        // to mount the other copy writable. Normal mirrored headers need only
        // one read. Otherwise validate the alternate first and reuse the table.
        for sb in [alternate, newest].into_iter().skip(usize::from(newest.same_publication(alternate))) {
            if !read_verified_slot(device, start, sb, &mut slot) {
                return Err(DunitFsError::CorruptMetadata);
            }
            let report = scan_nodes(&slot, &geom, &mut nodes)?;
            if !report.is_clean() {
                return Err(DunitFsError::CorruptMetadata);
            }
            if !exact_live_allocation(&slot[..geom.bitmap_len()], &geom, &nodes) {
                return Err(DunitFsError::InvalidAllocationBitmap);
            }
        }
        let published = publication_lba(headers, lba, newest);
        let mut fs = Self::from_metadata(device, start, newest, published, slot, nodes, false);
        if !newest.same_publication(alternate) {
            let mut raw = [0; BLOCK_SIZE];
            read_partition_block(device, start, geom.total_blocks, lba, &mut raw)?;
            if !SuperBlock::decode(&raw, geom.total_blocks)
                .is_some_and(|sb| sb.same_publication(newest))
            {
                return Err(DunitFsError::CorruptMetadata);
            }
            // Fresh reload has validated both checkpoints, and the newest
            // already exists on media. Mirror those exact bytes before any
            // future writer can reuse its predecessor's advertised slot.
            fs.publication = Some(FrozenPublication::mirror(newest, lba, raw));
        }
        Ok(fs)
    }

    fn from_metadata(
        device: BlockDeviceInfo,
        partition_start: u64,
        sb: SuperBlock,
        published_superblock: u64,
        slot_image: Vec<u8>,
        nodes: Vec<Option<Node>>,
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
            publication: None,
            installed_anchors_pinned: false,
            publication_failed: false,
            readahead: io::ReadAheadCache::new(),
        }
    }

    /// Write the inactive slot before publishing its CRC and generation.
    pub(super) fn commit(&mut self) -> VfsResult<()> {
        if self.geom.version == Version::V3 {
            return self.commit_v3();
        }
        if !self.dirty {
            return Ok(());
        }
        if self.read_only {
            return Err(VfsError::PermissionDenied);
        }
        self.publish_metadata_v2()
    }

    fn commit_v3(&mut self) -> VfsResult<()> {
        if self.publication.is_none() {
            if !self.dirty {
                return Ok(());
            }
            if self.read_only {
                return Err(VfsError::PermissionDenied);
            }
            let generation = self.generation.checked_add(1).ok_or(VfsError::IoError)?;
            self.refresh_node_table();
            let header = SuperBlock {
                generation,
                active_slot: 1 - self.active_slot,
                slot_crc: crc32(&self.slot_image),
                geom: self.geom,
            };
            self.publication = Some(FrozenPublication::new(header, self.published_superblock));
        }

        let pending = self.publication.as_mut().expect("prepared v3 publication");
        let device = self.device;
        let start = self.partition_start;
        let geom = self.geom;
        let image = &self.slot_image;
        let result = pending.advance(
            |inactive| {
                write_slot(device, start, &geom, inactive, image).map_err(|_| VfsError::IoError)
            },
            |lba, raw| {
                write_partition_block(device, start, geom.total_blocks, lba, raw)
                    .map_err(|_| VfsError::IoError)
            },
            || block::write_barrier(device.name).map_err(|_| VfsError::IoError),
        );
        self.publication_failed = result.is_err();
        result?;
        self.generation = pending.generation;
        self.active_slot = pending.active_slot;
        self.published_superblock = BACKUP_SB;
        self.publication = None;
        self.dirty = false;
        Ok(())
    }

    fn publish_metadata_v2(&mut self) -> VfsResult<()> {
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

fn publication_lba(headers: [Option<SuperBlock>; 2], lba: u64, sb: SuperBlock) -> u64 {
    // When the backup mirrors the selected publication, continue to write the
    // primary first. Otherwise preserve whichever header carries that slot.
    if headers[1].is_some_and(|backup| backup.same_publication(sb)) { BACKUP_SB } else { lba }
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

fn reserve_nodes(geom: &Geometry) -> Result<Vec<Option<Node>>> {
    let count = geom.version.nodes();
    let mut nodes = Vec::new();
    nodes.try_reserve_exact(count).map_err(|_| DunitFsError::OutOfMemory)?;
    nodes.resize_with(count, || None);
    Ok(nodes)
}

fn scan_nodes(slot: &[u8], geom: &Geometry, nodes: &mut [Option<Node>]) -> Result<FsckReport> {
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

fn exact_live_allocation(bitmap: &[u8], geom: &Geometry, nodes: &[Option<Node>]) -> bool {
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

fn check_generations(
    device: BlockDeviceInfo,
    start: u64,
    partition_blocks: u64,
    slot: &mut Vec<u8>,
) -> Result<FsckReport> {
    let headers = match read_superblocks(device, start, partition_blocks) {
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
        if !read_verified_slot(device, start, sb, slot) {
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

/// Scan a partition without altering its mounted state or on-disk metadata.
pub fn fsck(
    device: BlockDeviceInfo,
    partition_start: u64,
    partition_blocks: u64,
) -> Result<FsckReport> {
    check_generations(device, partition_start, partition_blocks, &mut Vec::new())
}
