// Shared DunitFS wire model. Included once by the mounted x86 filesystem or
// the read-only ARM qualification owner; neither duplicates disk decoding.
use alloc::string::String;
use crate::fs::vfs::{FileType, VfsError};

#[path = "dunitfs_bitmap.rs"]
mod bitmap;
#[cfg(target_arch = "x86_64")]
use bitmap::bit_get;
#[path = "dunitfs_crc.rs"]
mod checksum;
use checksum::crc32;
#[path = "dunitfs_wire.rs"]
mod wire;
#[cfg(target_arch = "x86_64")]
use wire::canonical_path;
use wire::{Geometry, Version};
#[path = "dunitfs_recovery.rs"]
mod recovery;
pub use recovery::FsckReport;
#[cfg(target_arch = "x86_64")]
pub use recovery::FsckVerdict;

// ====================================================================
// DunitFS v2/v3 on-disk format
//
// Layout (all relative to the partition start, 512-byte blocks):
//   block 0            primary superblock
//   block 1            backup  superblock
//   slot 0             [allocation bitmap | node table]
//   slot 1             [allocation bitmap | node table]  (COW ping-pong)
//   data region        file extents
//
// Each superblock carries a monotonically increasing `generation` and the
// index of the metadata slot it describes, plus a CRC of that slot image.
// A commit writes the new metadata image to the *inactive* slot, then
// publishes a superblock (gen+1) that points at it. The confirmed superblock
// and its slot stay intact until publication in the other copy. With matching
// copies, the primary is updated first.
//
// Recovery (`load`): among the superblocks with a valid magic/version/CRC,
// pick the highest generation whose referenced slot still matches its
// recorded `slot_crc`. A torn slot write fails the CRC check and the loader
// falls back to an older valid generation.
//
// Data blocks are written in place and are NOT crash-atomic; only metadata
// (bitmap + node table + superblock) is. Uncommitted allocations revert on
// crash because the bitmap reverts with the rest of the metadata, so any
// orphaned data blocks are simply marked free again. `fsync`/`close` commit
// the deferred metadata; structural ops commit immediately.
// ====================================================================
const BLOCK_SIZE: usize = 512;
const NODE_SIZE: usize = 256;
const PATH_SIZE: usize = 120;
const MAX_EXTENTS: usize = 6;
const PRIMARY_SB: u64 = 0;
const BACKUP_SB: u64 = 1;
const FIRST_SLOT_START: u64 = 2;
#[cfg(target_arch = "x86_64")]
const DEFAULT_FILE_MODE: u16 = 0o644;
#[cfg(target_arch = "x86_64")]
const DEFAULT_DIR_MODE: u16 = 0o755;
const SB_CRC_OFFSET: usize = 508;
const NODE_CRC_OFFSET: usize = 252;

// The same full internal error vocabulary is used by the mounted owner.
#[cfg_attr(target_arch = "aarch64", allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DunitFsError {
    InvalidBlockSize,
    PartitionTooSmall,
    InvalidSuperblock,
    CorruptMetadata,
    InvalidAllocationBitmap,
    UnsupportedOrdering,
    AlreadyMounted,
    OutOfMemory,
    Io,
    Vfs(VfsError),
}

#[cfg(target_arch = "x86_64")]
impl DunitFsError {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InvalidBlockSize => "block size must be 512 bytes",
            Self::PartitionTooSmall => "partition is too small",
            Self::InvalidSuperblock => "invalid DunitFS superblock",
            Self::CorruptMetadata => "corrupt DunitFS metadata",
            Self::InvalidAllocationBitmap => "inconsistent DunitFS allocation bitmap",
            Self::UnsupportedOrdering => "device does not confirm DunitFS write ordering",
            Self::AlreadyMounted => "DunitFS is already mounted",
            Self::OutOfMemory => "insufficient memory for DunitFS metadata",
            Self::Io => "block I/O error",
            Self::Vfs(_) => "VFS mount error",
        }
    }
}

// Keep decoded on-disk fields identical; private recovery does not assign
// cache identity or expose writable inode operations.
#[cfg_attr(target_arch = "aarch64", allow(dead_code))]
struct Node {
    path: String,
    file_type: FileType,
    mode: u16,
    size: u64,
    ctime_ns: u64,
    mtime_ns: u64,
    extents: [(u64, u64); MAX_EXTENTS],
    extent_count: usize,
    cache_id: u64,
}

#[cfg(target_arch = "x86_64")]
impl Node {
    fn allocated_blocks(&self) -> u64 {
        self.extents[..self.extent_count]
            .iter()
            .map(|(_, len)| *len)
            .sum()
    }
}

fn extents_overlap(left: &Node, right: &Node) -> bool {
    for (lstart, llen) in &left.extents[..left.extent_count] {
        for (rstart, rlen) in &right.extents[..right.extent_count] {
            if lstart < &(rstart + rlen) && rstart < &(lstart + llen) {
                return true;
            }
        }
    }
    false
}
