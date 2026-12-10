//! Check the DunitFS v2 recovery report against a read-only disk image.

use crate::drivers::block::{self, BlockDeviceInfo, BlockError};
use crate::dunitfs::{self, FsckVerdict};
use std::sync::Mutex;

const BLOCK_SIZE: usize = 512;
const PARTITION_BLOCKS: usize = 128;
const NODE_SIZE: usize = 256;
const NODE_COUNT: usize = 64;
// This partition's allocation bitmap fits in one sector.
const SLOT_BLOCKS: usize = 1 + NODE_COUNT * NODE_SIZE / BLOCK_SIZE;
const SLOT_BYTES: usize = SLOT_BLOCKS * BLOCK_SIZE;
const DATA_START: usize = 2 + 2 * SLOT_BLOCKS;
const DEVICE: BlockDeviceInfo = BlockDeviceInfo {
    name: "metadata-test",
    driver: "memory",
    block_size: BLOCK_SIZE,
    blocks: PARTITION_BLOCKS as u64,
    readonly: true,
};

static IMAGE: Mutex<[u8; PARTITION_BLOCKS * BLOCK_SIZE]> =
    Mutex::new([0; PARTITION_BLOCKS * BLOCK_SIZE]);

fn read_block(lba: u64, buffer: &mut [u8]) -> Result<usize, BlockError> {
    let offset = lba as usize * BLOCK_SIZE;
    let image = IMAGE.lock().unwrap();
    buffer.copy_from_slice(&image[offset..offset + buffer.len()]);
    Ok(buffer.len())
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320 & 0u32.wrapping_sub(crc & 1));
        }
    }
    !crc
}

fn slot(extents: &[(&str, usize, usize)], allocated: &[usize]) -> [u8; SLOT_BYTES] {
    let mut slot = [0; SLOT_BYTES];
    for block in (0..DATA_START).chain(allocated.iter().copied()) {
        slot[block / 8] |= 1 << (block % 8);
    }
    for (entry, &(path, start, len)) in slot[BLOCK_SIZE..].chunks_exact_mut(NODE_SIZE).zip(extents)
    {
        entry[0] = 1; // occupied
        entry[1] = 1; // regular file
        entry[2..4].copy_from_slice(&0o644u16.to_le_bytes());
        entry[4] = 1; // one extent
        entry[8..16].copy_from_slice(&((len * BLOCK_SIZE) as u64).to_le_bytes());
        entry[32..40].copy_from_slice(&(start as u64).to_le_bytes());
        entry[40..48].copy_from_slice(&(len as u64).to_le_bytes());
        entry[128..130].copy_from_slice(&(path.len() as u16).to_le_bytes());
        entry[132..132 + path.len()].copy_from_slice(path.as_bytes());
        let checksum_offset = NODE_SIZE - 4;
        let checksum = crc32(&entry[..checksum_offset]);
        entry[checksum_offset..].copy_from_slice(&checksum.to_le_bytes());
    }
    slot
}

fn write_generation(disk: &mut [u8], lba: usize, generation: u64, image: &[u8; SLOT_BYTES]) {
    let block = &mut disk[lba * BLOCK_SIZE..(lba + 1) * BLOCK_SIZE];
    block[..8].copy_from_slice(b"DUNITFS2");
    for (offset, value) in [
        (8, 2),                  // version
        (12, BLOCK_SIZE as u32), // logical sector size
        (32, lba as u32),        // slot index
        (36, NODE_COUNT as u32),
        (40, NODE_SIZE as u32),
        (44, 1), // bitmap sectors
        (48, SLOT_BLOCKS as u32),
        (52, 6),   // extent limit
        (56, 120), // path limit
        (88, crc32(image)),
    ] {
        block[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    for (offset, value) in [
        (16, PARTITION_BLOCKS as u64),
        (24, generation),
        (64, 2),
        (72, (2 + SLOT_BLOCKS) as u64),
        (80, DATA_START as u64),
    ] {
        block[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
    }
    let checksum_offset = BLOCK_SIZE - 4;
    let checksum = crc32(&block[..checksum_offset]);
    block[checksum_offset..].copy_from_slice(&checksum.to_le_bytes());

    let slot_offset = (2 + lba * SLOT_BLOCKS) * BLOCK_SIZE;
    disk[slot_offset..slot_offset + SLOT_BYTES].copy_from_slice(image);
}

#[test]
fn fsck_recovers_clean_generation_and_counts_overlapping_missing_blocks_once() {
    let _up = crate::KERNEL.lock().unwrap();
    block::register_device(DEVICE, read_block, |_, _| unreachable!("read-only fixture"));
    let old = slot(&[("/older", DATA_START, 1)], &[DATA_START]);
    let newer = slot(
        &[("/later-a", DATA_START + 2, 5), ("/later-b", DATA_START, 5)],
        &[DATA_START, DATA_START + 4],
    );
    {
        let mut disk = IMAGE.lock().unwrap();
        write_generation(&mut disk[..], 0, 2, &newer);
        write_generation(&mut disk[..], 1, 1, &old);
    }

    let clean = dunitfs::fsck(DEVICE, 0, PARTITION_BLOCKS as u64).unwrap();
    assert!(matches!(clean.verdict, FsckVerdict::Clean));
    assert!(clean.primary_ok && clean.backup_ok && clean.slot_crc_ok);
    assert_eq!(clean.generation, 1);
    assert_eq!(
        (clean.nodes_total, clean.nodes_ok, clean.nodes_corrupt),
        (1, 1, 0)
    );
    assert_eq!((clean.extent_errors, clean.bitmap_errors), (0, 0));

    // Invalidate only the older slot. Both superblock CRCs still match.
    IMAGE.lock().unwrap()[(2 + SLOT_BLOCKS) * BLOCK_SIZE] ^= 1;
    let degraded = dunitfs::fsck(DEVICE, 0, PARTITION_BLOCKS as u64).unwrap();
    assert!(matches!(degraded.verdict, FsckVerdict::Degraded));
    assert!(degraded.primary_ok && degraded.backup_ok && degraded.slot_crc_ok);
    assert_eq!(degraded.generation, 2);
    assert_eq!(
        (
            degraded.nodes_total,
            degraded.nodes_ok,
            degraded.nodes_corrupt
        ),
        (2, 2, 0)
    );
    assert_eq!(degraded.extent_errors, 1);
    assert_eq!(degraded.duplicate_paths, 0);
    // The two extents span seven distinct blocks, and two bits are set.
    assert_eq!(degraded.bitmap_errors, 5);
}
