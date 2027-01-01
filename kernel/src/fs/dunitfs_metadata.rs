//! DunitFS slot I/O, generation selection and integrity checks.

use super::bitmap::mark_used;
use super::{
    crc32, extents_overlap, io, is_mounted, read_partition_block,
    validate_geometry, validate_partition, write_partition_block, BlockDeviceInfo, DunitFs,
    DunitFsError, FrozenPublication, Geometry, Node, Version, BACKUP_SB, BLOCK_SIZE,
    NODE_SIZE, PRIMARY_SB,
    wire::{encode_node, SuperBlock},
};
use crate::drivers::block::{self, BlockDurability};
use crate::fs::vfs::{Result as VfsResult, VfsError};
use alloc::vec::Vec;

type Result<T> = core::result::Result<T, DunitFsError>;

pub(super) use super::recovery::reserve_slot;
use super::recovery::{newest_first, reserve_nodes, scan_nodes, exact_live_allocation, safe_legacy_allocation};
use super::FsckReport;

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
    device: BlockDeviceInfo, start: u64, blocks: u64,
) -> Result<[Option<SuperBlock>; 2]> {
    validate_partition(device, start, blocks)?;
    super::recovery::read_superblocks(blocks, &mut |relative, bytes|
        io::read_partition_blocks(device, start, blocks, relative, bytes))
}

fn read_verified_slot(
    device: BlockDeviceInfo, start: u64, sb: SuperBlock, slot: &mut [u8],
) -> bool {
    super::recovery::read_verified_slot(sb, slot, &mut |relative, bytes|
        io::read_partition_blocks(device, start, sb.geom.total_blocks, relative, bytes))
}

#[cfg(feature = "boot-smoke-tests")]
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

/// Prepared directory-only v3 seed for a trusted installed profile. No
/// application names or directory policy are embedded in the formatter.
pub(crate) struct PreparedSeededV3 {
    device: BlockDeviceInfo,
    start: u64,
    geom: Geometry,
    slot: Vec<u8>,
    scratch: Vec<u8>,
}

impl PreparedSeededV3 {
    pub(crate) fn new(
        device: BlockDeviceInfo, start: u64, blocks: u64, seed: &[u8],
    ) -> Result<Self> {
        if is_mounted() { return Err(DunitFsError::AlreadyMounted); }
        Self::prepare(device,start,blocks,seed)
    }
    // Host fixture uses an independent in-memory device; other host tests
    // permanently publish a global root in the same process.
    #[cfg(test)]
    pub(crate) fn prepare_fixture(device:BlockDeviceInfo,start:u64,blocks:u64,seed:&[u8])->Result<Self>{
        Self::prepare(device,start,blocks,seed)
    }
    fn prepare(device:BlockDeviceInfo,start:u64,blocks:u64,seed:&[u8])->Result<Self>{
        let geom = Geometry::derive(blocks, Version::V3).ok_or(DunitFsError::InvalidSuperblock)?;
        validate_geometry(device, start, blocks, &geom)?;
        if device.readonly || !matches!(block::durability(device.name),
            Ok(BlockDurability::OnWrite | BlockDurability::Explicit))
        { return Err(DunitFsError::UnsupportedOrdering); }
        if seed.len() != geom.version.nodes() * NODE_SIZE {
            return Err(DunitFsError::CorruptMetadata);
        }
        let mut slot = Vec::new();
        reserve_slot(&mut slot, &geom)?;
        slot.fill(0);
        mark_used(&mut slot[..geom.bitmap_len()], 0, geom.data_start);
        slot[geom.bitmap_len()..].copy_from_slice(seed);
        let mut nodes = reserve_nodes(&geom)?;
        let report = scan_nodes(&slot, &geom, &mut nodes)?;
        if !report.is_clean() || report.nodes_total == 0
            || !exact_live_allocation(&slot[..geom.bitmap_len()], &geom, &nodes)
        { return Err(DunitFsError::CorruptMetadata); }
        for (raw, node) in seed.chunks_exact(NODE_SIZE).zip(nodes.iter()) {
            match node {
                None if raw.iter().all(|&b| b == 0) => {}
                Some(node) if node.file_type == super::FileType::Directory && node.mode == 0o755
                    && node.size == 0 && node.extent_count == 0 && node.ctime_ns == 0 && node.mtime_ns == 0 =>
                {
                    let mut canonical = [0; NODE_SIZE];
                    encode_node(&mut canonical, node);
                    if canonical.as_slice() != raw { return Err(DunitFsError::CorruptMetadata); }
                }
                _ => return Err(DunitFsError::CorruptMetadata),
            }
        }
        for required in ["users", "var"] {
            if !nodes.iter().flatten().any(|node| node.path == required) {
                return Err(DunitFsError::CorruptMetadata);
            }
        }
        let scratch_len = slot.len().min(block::BLOCK_DMA_BUFFER_BYTES);
        let mut scratch = Vec::new();
        scratch.try_reserve_exact(scratch_len).map_err(|_| DunitFsError::OutOfMemory)?;
        scratch.resize(scratch_len, 0);
        Ok(Self { device, start, geom, slot, scratch })
    }

    /// Only call inside an explicitly approved payload extent. All failures
    /// leave GPT publication to the caller; no partial format is success.
    pub(crate) fn write_and_verify(&mut self) -> Result<()> {
        let Self { device, start, geom, slot, scratch } = self;
        let barrier = || block::write_barrier(device.name).map_err(|_| DunitFsError::Io);
        io::write_partition_blocks(*device, *start, geom.total_blocks, PRIMARY_SB, &[0;2*BLOCK_SIZE])?;
        barrier()?;
        scratch.fill(0);
        let mut done = 0usize;
        while done < slot.len() {
            let count = scratch.len().min(slot.len()-done);
            io::write_partition_blocks(*device, *start, geom.total_blocks,
                geom.slot_start(1)+(done/BLOCK_SIZE) as u64, &scratch[..count])?;
            done += count;
        }
        write_slot(*device, *start, geom, 0, slot)?;
        barrier()?;
        let sb = SuperBlock { geom: *geom, generation: 1, active_slot: 0, slot_crc: crc32(slot) };
        let mut expected = [0; BLOCK_SIZE];
        sb.encode(&mut expected);
        write_partition_block(*device, *start, geom.total_blocks, PRIMARY_SB, &expected)?;
        write_partition_block(*device, *start, geom.total_blocks, BACKUP_SB, &expected)?;
        barrier()?;
        for lba in [PRIMARY_SB, BACKUP_SB] {
            let mut raw = expected.map(|b| !b);
            read_partition_block(*device, *start, geom.total_blocks, lba, &mut raw)?;
            if raw != expected { return Err(DunitFsError::CorruptMetadata); }
        }
        for active in [true, false] {
            let mut done = 0usize;
            while done < slot.len() {
                let count = scratch.len().min(slot.len()-done);
                let out = &mut scratch[..count];
                let wanted = &slot[done..done+count];
                if active { for (byte, want) in out.iter_mut().zip(wanted) { *byte = !*want; } }
                else { out.fill(0xff); }
                io::read_partition_blocks(*device, *start, geom.total_blocks,
                    geom.slot_start(if active {0}else{1})+(done/BLOCK_SIZE) as u64, out)?;
                if (active && &*out != wanted) || (!active && out.iter().any(|&b| b != 0)) {
                    return Err(DunitFsError::CorruptMetadata);
                }
                done += count;
            }
        }
        Ok(())
    }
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

    #[cfg(test)]
    pub(crate) fn load_legacy_for_test(device: BlockDeviceInfo, start: u64, blocks: u64) -> Result<Self> {
        Self::load(device, start, blocks)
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
                let bitmap = &slot[..geom.bitmap_len()];
                // A CRC-valid legacy slot may claim live sectors as free.
                // Never give the allocator that image: prefer an older safe
                // generation or the existing read-only salvage path. Keep
                // historical v2 extra allocated bits compatible.
                let allocation_safe = if installed_data {
                    exact_live_allocation(bitmap, &geom, &nodes)
                } else {
                    safe_legacy_allocation(bitmap, &geom, &nodes)
                };
                if allocation_safe {
                    let published = publication_lba(headers, lba, sb);
                    return Ok(Self::from_metadata(device, partition_start, sb, published, slot, nodes, false));
                }
                if installed_data { return Err(DunitFsError::InvalidAllocationBitmap); }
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
            managed_domains: super::ManagedDomains::new(),
            next_handle: 1,
            dirty: false,
            payload_needs_barrier: false,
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
                if self.payload_needs_barrier {
                    // A failed multi-sector transfer can leave a written
                    // prefix without any new metadata. Do not invent a
                    // generation, but order those writes before claiming
                    // fsync/close success. Leave the obligation on error.
                    block::write_barrier(self.device.name).map_err(|_| VfsError::IoError)?;
                    self.payload_needs_barrier = false;
                }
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
        self.payload_needs_barrier = false;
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

fn check_generations(
    device: BlockDeviceInfo, start: u64, partition_blocks: u64, slot: &mut Vec<u8>,
) -> Result<FsckReport> {
    // The historical checker reports an invalid geometry as unrecoverable
    // rather than a transport syscall failure. Preserve that distinction.
    if let Err(error) = validate_partition(device, start, partition_blocks) {
        return match error {
            DunitFsError::PartitionTooSmall | DunitFsError::InvalidBlockSize => Ok(FsckReport::default()),
            _ => Err(error),
        };
    }
    super::recovery::check_generations(partition_blocks, slot, &mut |relative, bytes|
        io::read_partition_blocks(device, start, partition_blocks, relative, bytes))
}

/// Scan a partition without altering its mounted state or on-disk metadata.
pub fn fsck(
    device: BlockDeviceInfo,
    partition_start: u64,
    partition_blocks: u64,
) -> Result<FsckReport> {
    check_generations(device, partition_start, partition_blocks, &mut Vec::new())
}
