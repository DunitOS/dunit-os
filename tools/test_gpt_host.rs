//! Exercise the real GPT reader/writer, including installer read-back checks.
mod drivers {
    pub mod block {
        use std::{cell::RefCell, collections::BTreeMap};

        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum BlockError {
            Io,
        }

        #[derive(Clone, Copy)]
        pub struct BlockDeviceInfo {
            pub block_size: usize,
            pub blocks: u64,
            pub name: &'static str,
            pub readonly: bool,
        }

        thread_local! {
            static DISK: RefCell<BTreeMap<u64, Vec<u8>>> = RefCell::new(BTreeMap::new());
        }

        pub fn read_block(_: &str, lba: u64, buf: &mut [u8]) -> Result<usize, BlockError> {
            DISK.with_borrow(|disk| {
                buf.copy_from_slice(disk.get(&lba).ok_or(BlockError::Io)?);
                Ok(buf.len())
            })
        }

        pub fn write_block(_: &str, lba: u64, buf: &[u8]) -> Result<usize, BlockError> {
            DISK.with_borrow_mut(|disk| disk.insert(lba, buf.to_vec()));
            Ok(buf.len())
        }

        pub fn change(lba: u64, offset: usize, mask: u8) {
            DISK.with_borrow_mut(|disk| disk.get_mut(&lba).unwrap()[offset] ^= mask);
        }
    }
}

#[path = "../kernel/src/storage/gpt.rs"]
mod gpt;
use drivers::block::{self, BlockDeviceInfo};
use gpt::{GptError, PartitionSpec, GPT_ENTRY_COUNT};

const GUID: [u8; 16] = [42; 16];
const LAYOUT: [PartitionSpec<'static>; 2] = [
    PartitionSpec {
        type_guid: [1; 16],
        unique_guid: [11; 16],
        first_lba: 40,
        last_lba: 79,
        attributes: 0,
        name: "ESP",
    },
    PartitionSpec {
        type_guid: [2; 16],
        unique_guid: [12; 16],
        first_lba: 80,
        last_lba: 205,
        attributes: 0,
        name: "Dunit system",
    },
];

fn install(block_size: usize, blocks: u64) -> BlockDeviceInfo {
    let device = BlockDeviceInfo {
        block_size,
        blocks,
        name: "host fixture",
        readonly: false,
    };
    gpt::write(device, GUID, &LAYOUT).unwrap();
    device
}

#[test]
fn verifies_both_copies_and_large_disk_protective_size() {
    for (block_size, blocks) in [(512, 256), (4096, u64::from(u32::MAX) + 32)] {
        let device = install(block_size, blocks);
        gpt::verify_written_layout(device, GUID, &LAYOUT, GPT_ENTRY_COUNT).unwrap();
        let table = gpt::read(device).unwrap();
        assert_eq!(table.partition_count, 2);
        let partition = table.partitions[1].unwrap();
        assert_eq!(partition.name(), "Dunit system");
        assert_eq!(partition.blocks(), 126);
    }
}

#[test]
fn rejects_corrupt_backup_header_and_entries() {
    let device = install(512, 256);
    let backup_header = device.blocks - 1;
    let backup_entries = backup_header - 32;

    block::change(backup_header, 16, 1);
    assert_eq!(
        gpt::verify_written_layout(device, GUID, &LAYOUT, GPT_ENTRY_COUNT),
        Err(GptError::InvalidHeaderCrc),
    );
    block::change(backup_header, 16, 1);
    block::change(backup_entries, 56, 1);
    assert_eq!(
        gpt::verify_written_layout(device, GUID, &LAYOUT, GPT_ENTRY_COUNT),
        Err(GptError::InvalidTableCrc),
    );
    assert!(gpt::read(device).is_ok(), "ordinary primary reads are unchanged");
}

#[test]
fn rejects_valid_backup_from_another_install() {
    let device = install(512, 256);
    let mut primary = vec![vec![0; device.block_size]; 34];
    for (lba, data) in primary.iter_mut().enumerate() {
        block::read_block(device.name, lba as u64, data).unwrap();
    }
    gpt::write(device, [21; 16], &LAYOUT).unwrap();
    for (lba, data) in primary.iter().enumerate() {
        block::write_block(device.name, lba as u64, data).unwrap();
    }

    assert!(gpt::read(device).is_ok());
    assert_eq!(
        gpt::verify_written_layout(device, GUID, &LAYOUT, GPT_ENTRY_COUNT),
        Err(GptError::InvalidHeader),
    );
}

#[test]
fn rejects_readable_layout_if_expected_partition_identity_or_bounds_differ() {
    let device = install(512, 256);
    let mut wrong = LAYOUT;
    wrong[1].last_lba -= 1;
    assert_eq!(
        gpt::verify_written_layout(device, GUID, &wrong, GPT_ENTRY_COUNT),
        Err(GptError::InvalidHeader),
    );
    wrong = LAYOUT;
    wrong[1].unique_guid = [13; 16];
    assert_eq!(
        gpt::verify_written_layout(device, GUID, &wrong, GPT_ENTRY_COUNT),
        Err(GptError::InvalidHeader),
    );
}

#[test]
fn rejects_invalid_protective_entry_even_with_intact_signature() {
    let device = install(512, 256);
    for offset in [450, 454, 458, 466] {
        block::change(0, offset, 1);
        assert_eq!(
            gpt::verify_written_layout(device, GUID, &LAYOUT, GPT_ENTRY_COUNT),
            Err(GptError::InvalidHeader),
            "MBR byte {offset} must be checked",
        );
        block::change(0, offset, 1);
    }
    gpt::verify_written_layout(device, GUID, &LAYOUT, GPT_ENTRY_COUNT).unwrap();
}

fn fixture_crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in data {
        for bit in 0..8 {
            let feedback = (crc ^ (u32::from(byte) >> bit)) & 1;
            crc >>= 1;
            if feedback != 0 {
                crc ^= 0xedb8_8320;
            }
        }
    }
    !crc
}

#[test]
fn accepts_only_the_expected_limine_bios_entry_count() {
    let device = install(512, 256);
    let count = 104u32;
    let used_blocks = u64::from(count) / 4;
    let backup_header = device.blocks - 1;
    for (header_lba, first_entry) in [(1, 2), (backup_header, backup_header - 32)] {
        let mut entries = Vec::new();
        let mut block = [0; 512];
        for lba in first_entry..first_entry + used_blocks {
            block::read_block(device.name, lba, &mut block).unwrap();
            entries.extend_from_slice(&block);
        }
        let entries_crc = fixture_crc32(&entries);
        // BIOS stage data lives outside the newly declared array.
        for lba in first_entry + used_blocks..first_entry + 32 {
            block::write_block(device.name, lba, &[0x35; 512]).unwrap();
        }
        block::read_block(device.name, header_lba, &mut block).unwrap();
        block[80..84].copy_from_slice(&count.to_le_bytes());
        block[88..92].copy_from_slice(&entries_crc.to_le_bytes());
        block[16..20].fill(0);
        let header_crc = fixture_crc32(&block[..92]);
        block[16..20].copy_from_slice(&header_crc.to_le_bytes());
        block::write_block(device.name, header_lba, &block).unwrap();
    }
    assert!(gpt::read(device).is_ok());
    gpt::verify_written_layout(device, GUID, &LAYOUT, count).unwrap();
    assert_eq!(
        gpt::verify_written_layout(device, GUID, &LAYOUT, GPT_ENTRY_COUNT),
        Err(GptError::InvalidHeader),
    );
}
