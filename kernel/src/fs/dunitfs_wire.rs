//! Exact wire layouts for DunitFS v2 and the opt-in v3 capacity format.

use alloc::string::String;

use super::{crc32, DunitFsError, FileType, Node, BLOCK_SIZE, FIRST_SLOT_START,
    MAX_EXTENTS, NODE_SIZE, PATH_SIZE, SB_CRC_OFFSET};
#[cfg(target_arch = "x86_64")]
use super::NODE_CRC_OFFSET;

// Resource ceiling; the on-disk fields and v3 record layout are unchanged.
pub(crate) const V3_MAX_BLOCKS: u64 = 16 * 1024 * 1024 * 1024 / BLOCK_SIZE as u64;

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub(super) enum Version {
    V2 = 2,
    V3 = 3,
}

impl Version {
    pub(super) const fn nodes(self) -> usize {
        match self {
            Self::V2 => 64,
            Self::V3 => 1024,
        }
    }

    pub(super) const fn magic(self) -> &'static [u8; 8] {
        match self {
            Self::V2 => b"DUNITFS2",
            Self::V3 => b"DUNITFS3",
        }
    }

    fn from_magic(magic: &[u8]) -> Option<Self> {
        match magic {
            b"DUNITFS2" => Some(Self::V2),
            b"DUNITFS3" => Some(Self::V3),
            _ => None,
        }
    }
}

pub(super) fn canonical_path(path: &str) -> bool {
    !path.as_bytes().contains(&0)
        && path.split('/').all(|part| !matches!(part, "" | "." | ".."))
}

/// Geometry is derived from the supplied partition bounds, never from an
/// unvalidated disk field. The formatter uses the same fixed layouts.
#[derive(Clone, Copy)]
pub(super) struct Geometry {
    pub(super) version: Version,
    pub(super) total_blocks: u64,
    pub(super) bitmap_blocks: u64,
    pub(super) slot_blocks: u64,
    pub(super) slot0_start: u64,
    pub(super) slot1_start: u64,
    pub(super) data_start: u64,
}

impl Geometry {
    pub(super) fn derive(total_blocks: u64, version: Version) -> Option<Self> {
        if version == Version::V3 && total_blocks > V3_MAX_BLOCKS {
            return None;
        }
        let bitmap_blocks = total_blocks.div_ceil((8 * BLOCK_SIZE) as u64);
        let table_blocks = (version.nodes() * NODE_SIZE / BLOCK_SIZE) as u64;
        let slot_blocks = bitmap_blocks.checked_add(table_blocks)?;
        // Both counts are stored as u32 in either wire version.
        u32::try_from(slot_blocks).ok()?;
        usize::try_from(slot_blocks.checked_mul(BLOCK_SIZE as u64)?).ok()?;
        let slot0_start = FIRST_SLOT_START;
        let slot1_start = slot0_start.checked_add(slot_blocks)?;
        let data_start = slot1_start.checked_add(slot_blocks)?;
        Some(Self { version, total_blocks, bitmap_blocks, slot_blocks, slot0_start, slot1_start, data_start })
    }

    pub(super) fn bitmap_len(&self) -> usize {
        (self.bitmap_blocks * BLOCK_SIZE as u64) as usize
    }

    pub(super) fn slot_bytes(&self) -> usize {
        (self.slot_blocks * BLOCK_SIZE as u64) as usize
    }

    pub(super) fn slot_start(&self, slot: u32) -> u64 {
        if slot == 0 {
            self.slot0_start
        } else {
            self.slot1_start
        }
    }
}
/// A decoded and geometry-checked superblock.
#[derive(Clone, Copy)]
pub(super) struct SuperBlock {
    pub(super) generation: u64,
    pub(super) active_slot: u32,
    pub(super) slot_crc: u32,
    pub(super) geom: Geometry,
}

impl SuperBlock {
    pub(super) fn same_publication(self, other: Self) -> bool {
        self.geom.version == other.geom.version
            && self.generation == other.generation
            && self.active_slot == other.active_slot
            && self.slot_crc == other.slot_crc
    }

    #[cfg(target_arch = "x86_64")]
    pub(super) fn encode(&self, block: &mut [u8; BLOCK_SIZE]) {
        block.fill(0);
        block[..8].copy_from_slice(self.geom.version.magic());
        put_u32(block, 8, self.geom.version as u32);
        put_u32(block, 12, BLOCK_SIZE as u32);
        put_u64(block, 16, self.geom.total_blocks);
        put_u64(block, 24, self.generation);
        put_u32(block, 32, self.active_slot);
        put_u32(block, 36, self.geom.version.nodes() as u32);
        put_u32(block, 40, NODE_SIZE as u32);
        put_u32(block, 44, self.geom.bitmap_blocks as u32);
        put_u32(block, 48, self.geom.slot_blocks as u32);
        put_u32(block, 52, MAX_EXTENTS as u32);
        put_u32(block, 56, PATH_SIZE as u32);
        put_u64(block, 64, self.geom.slot0_start);
        put_u64(block, 72, self.geom.slot1_start);
        put_u64(block, 80, self.geom.data_start);
        put_u32(block, 88, self.slot_crc);
        let checksum = crc32(&block[..SB_CRC_OFFSET]);
        put_u32(block, SB_CRC_OFFSET, checksum);
    }

    pub(super) fn decode(block: &[u8; BLOCK_SIZE], total_blocks: u64) -> Option<Self> {
        let version = Version::from_magic(&block[..8])?;
        let expected = Geometry::derive(total_blocks, version)?;
        if get_u32(block, 8) != version as u32
            || get_u32(block, 12) != BLOCK_SIZE as u32
            || get_u64(block, 16) != expected.total_blocks
            || get_u32(block, 36) != version.nodes() as u32
            || get_u32(block, 40) != NODE_SIZE as u32
            || get_u32(block, 44) != expected.bitmap_blocks as u32
            || get_u32(block, 48) != expected.slot_blocks as u32
            || get_u32(block, 52) != MAX_EXTENTS as u32
            || get_u32(block, 56) != PATH_SIZE as u32
            || (version == Version::V3 && get_u32(block, 60) != 0)
            || get_u64(block, 64) != expected.slot0_start
            || get_u64(block, 72) != expected.slot1_start
            || get_u64(block, 80) != expected.data_start
            || get_u32(block, SB_CRC_OFFSET) != crc32(&block[..SB_CRC_OFFSET])
        {
            return None;
        }
        let active_slot = get_u32(block, 32);
        let generation = get_u64(block, 24);
        if active_slot > 1 || (version == Version::V3 && generation == 0)
            || expected.data_start >= total_blocks
        {
            return None;
        }
        Some(Self {
            generation,
            active_slot,
            slot_crc: get_u32(block, 88),
            geom: expected,
        })
    }
}

#[cfg(target_arch = "x86_64")]
pub(super) fn encode_node(entry: &mut [u8], node: &Node) {
    entry.fill(0);
    entry[0] = 1;
    entry[1] = match node.file_type {
        FileType::File => 1,
        FileType::Directory => 2,
        FileType::Device => 1,
    };
    put_u16(entry, 2, node.mode);
    entry[4] = node.extent_count as u8;
    put_u64(entry, 8, node.size);
    put_u64(entry, 16, node.ctime_ns);
    put_u64(entry, 24, node.mtime_ns);
    for (i, (start, len)) in node.extents.iter().enumerate() {
        put_u64(entry, 32 + i * 16, *start);
        put_u64(entry, 40 + i * 16, *len);
    }
    put_u16(entry, 128, node.path.len() as u16);
    entry[132..132 + node.path.len()].copy_from_slice(node.path.as_bytes());
    let checksum = crc32(&entry[..NODE_CRC_OFFSET]);
    put_u32(entry, NODE_CRC_OFFSET, checksum);
}

/// Decode a live 256-byte record after its record CRC has been verified.
pub(super) fn decode_node(entry: &[u8], geom: &Geometry) -> core::result::Result<Node, DunitFsError> {
    let v3 = geom.version == Version::V3;
    if v3 && entry[0] != 1 {
        return Err(DunitFsError::CorruptMetadata);
    }
    let file_type = match entry[1] {
        1 => FileType::File,
        2 => FileType::Directory,
        _ => return Err(DunitFsError::CorruptMetadata),
    };
    let extent_count = entry[4] as usize;
    if extent_count > MAX_EXTENTS {
        return Err(DunitFsError::CorruptMetadata);
    }
    let size = get_u64(entry, 8);
    let mut extents = [(0u64, 0u64); MAX_EXTENTS];
    for (i, slot) in extents.iter_mut().enumerate() {
        let start = get_u64(entry, 32 + i * 16);
        let len = get_u64(entry, 40 + i * 16);
        *slot = (start, len);
        if i < extent_count {
            if len == 0
                || start < geom.data_start
                || start.checked_add(len).is_none()
                || start + len > geom.total_blocks
            {
                return Err(DunitFsError::CorruptMetadata);
            }
        } else if start != 0 || len != 0 {
            return Err(DunitFsError::CorruptMetadata);
        }
    }
    let allocated = extents[..extent_count].iter().try_fold(0u64, |sum, &(_, len)| {
        sum.checked_add(len).ok_or(DunitFsError::CorruptMetadata)
    })?;
    let path_len = get_u16(entry, 128) as usize;
    if path_len == 0 || path_len > PATH_SIZE {
        return Err(DunitFsError::CorruptMetadata);
    }
    let path = core::str::from_utf8(&entry[132..132 + path_len])
        .map_err(|_| DunitFsError::CorruptMetadata)?;
    if file_type == FileType::Directory && (size != 0 || extent_count != 0) {
        return Err(DunitFsError::CorruptMetadata);
    }
    if size.div_ceil(BLOCK_SIZE as u64) > allocated
        || (v3 && (!canonical_path(path) || size.div_ceil(BLOCK_SIZE as u64) != allocated))
    {
        return Err(DunitFsError::CorruptMetadata);
    }
    let mut node_path = String::new();
    node_path.try_reserve_exact(path_len).map_err(|_| DunitFsError::OutOfMemory)?;
    node_path.push_str(path);
    Ok(Node {
        path: node_path,
        file_type,
        mode: get_u16(entry, 2),
        size,
        ctime_ns: get_u64(entry, 16),
        mtime_ns: get_u64(entry, 24),
        extents,
        extent_count,
        cache_id: 0,
    })
}

fn get_u16(data: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes(data[offset..offset + 2].try_into().unwrap())
}

pub(super) fn get_u32(data: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(data[offset..offset + 4].try_into().unwrap())
}

fn get_u64(data: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(data[offset..offset + 8].try_into().unwrap())
}

#[cfg(target_arch = "x86_64")]
fn put_u16(data: &mut [u8], offset: usize, value: u16) {
    data[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
}

#[cfg(target_arch = "x86_64")]
fn put_u32(data: &mut [u8], offset: usize, value: u32) {
    data[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

#[cfg(target_arch = "x86_64")]
fn put_u64(data: &mut [u8], offset: usize, value: u64) {
    data[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
}



#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_v3_geometry_at_old_and_new_capacity_boundaries() {
        for (total,bitmap,slot,start1,data,crc) in [
            (16_777_216,4096,4608,4610,9218,0xfd96f5f4),
            (16_777_217,4097,4609,4611,9220,0xe268121c),
            (20_611_072,5032,5544,5546,11090,0x70f5e897),
            (33_554_432,8192,8704,8706,17410,0x59cea71f),
        ] {
            let geom = Geometry::derive(total, Version::V3).unwrap();
            assert_eq!(geom.bitmap_blocks, bitmap);
            assert_eq!(geom.slot_blocks, slot);
            assert_eq!((geom.slot0_start, geom.slot1_start, geom.data_start), (2, start1, data));
            assert_eq!(geom.slot_bytes(), (slot * BLOCK_SIZE as u64) as usize);
            let mut empty = alloc::vec![0; geom.slot_bytes()];
            for block in 0..geom.data_start as usize {
                empty[block / 8] |= 1 << (block % 8);
            }
            assert_eq!(crc32(&empty), crc);
            let published = SuperBlock { geom, generation: 1, active_slot: 0, slot_crc: crc };
            let mut bytes = [0; BLOCK_SIZE];
            published.encode(&mut bytes);
            assert!(SuperBlock::decode(&bytes, total).is_some());
            assert!(SuperBlock::decode(&bytes, total + 1).is_none());
        }
        assert!(Geometry::derive(33_554_433, Version::V3).is_none());
        assert!(Geometry::derive(u64::MAX, Version::V3).is_none());
    }
}
