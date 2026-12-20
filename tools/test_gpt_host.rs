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
            static DISK: RefCell<BTreeMap<(String, u64), Vec<u8>>> = RefCell::new(BTreeMap::new());
        }

        pub fn read_block(name: &str, lba: u64, buf: &mut [u8]) -> Result<usize, BlockError> {
            DISK.with_borrow(|disk| {
                buf.copy_from_slice(disk.get(&(name.to_owned(), lba)).ok_or(BlockError::Io)?);
                Ok(buf.len())
            })
        }

        pub fn write_block(name: &str, lba: u64, buf: &[u8]) -> Result<usize, BlockError> {
            DISK.with_borrow_mut(|disk| disk.insert((name.to_owned(), lba), buf.to_vec()));
            Ok(buf.len())
        }

        pub fn change(lba: u64, offset: usize, mask: u8) {
            change_on("host fixture", lba, offset, mask);
        }

        pub fn change_on(name: &str, lba: u64, offset: usize, mask: u8) {
            DISK.with_borrow_mut(|disk| disk.get_mut(&(name.to_owned(), lba)).unwrap()[offset] ^= mask);
        }
    }
}

#[path = "../kernel/src/storage/boot_disk.rs"]
mod boot_disk;
#[path = "../kernel/src/storage/gpt.rs"]
mod gpt;
#[path = "../kernel/src/storage/policy.rs"]
mod policy;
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

mod boot_identity {
    use super::{block, boot_disk, gpt, policy, BlockDeviceInfo, PartitionSpec};
    use boot_disk::{BootGptIdentity, SelectionError};

    const BOOT: BootGptIdentity = BootGptIdentity {
        disk_guid: [0x61; 16],
        partition_guid: [0x62; 16],
    };
    const ESP: PartitionSpec<'static> = PartitionSpec {
        type_guid: policy::ESP_TYPE_GUID,
        unique_guid: BOOT.partition_guid,
        first_lba: 40,
        last_lba: 79,
        attributes: 0,
        name: "unrelated name",
    };
    const SYSTEM: PartitionSpec<'static> = PartitionSpec {
        type_guid: policy::DUNIT_SYSTEM_TYPE_GUID,
        unique_guid: [0x63; 16],
        first_lba: 80,
        last_lba: 159,
        attributes: 0,
        name: "not a policy input",
    };
    const DATA: PartitionSpec<'static> = PartitionSpec {
        type_guid: policy::DUNIT_DATA_TYPE_GUID,
        unique_guid: [0x64; 16],
        first_lba: 160,
        last_lba: 209,
        attributes: 0,
        name: "DUNIT-SYSTEM",
    };
    const FOREIGN: [u8; 16] = [0x65; 16];

    fn disk(
        name: &'static str,
        guid: [u8; 16],
        partitions: &[PartitionSpec<'_>],
    ) -> BlockDeviceInfo {
        let device = BlockDeviceInfo {
            block_size: 512,
            blocks: 256,
            name,
            readonly: false,
        };
        gpt::write(device, guid, partitions).unwrap();
        device
    }

    #[test]
    fn root_candidate_policy_does_not_change_the_existing_persist_partition_types() {
        let data = policy::classify(&policy::DUNIT_DATA_TYPE_GUID);
        let system = policy::classify(&policy::DUNIT_SYSTEM_TYPE_GUID);
        assert!(data.is_dunitfs() && system.is_dunitfs());
        assert_eq!((data.as_str(), system.as_str()), ("data", "system"));
    }

    #[test]
    fn exact_boot_disk_and_esp_choose_one_system_ignoring_device_order_and_labels() {
        let other = disk("vd0", [0x91; 16], &[PartitionSpec {
            unique_guid: [0x92; 16],
            ..ESP
        }, SYSTEM]);
        let boot = disk("sda", BOOT.disk_guid, &[ESP, SYSTEM, DATA]);
        for order in [[other, boot], [boot, other]] {
            let selected = boot_disk::select(Some(BOOT), order).unwrap();
            assert_eq!(selected.device.name, "sda");
            assert_eq!(selected.partition.index, 2);
            assert_eq!(selected.partition.first_lba, 80);
            assert_eq!(selected.partition.blocks(), 80);
            let data = selected.data.unwrap();
            assert_eq!((data.index, data.first_lba, data.blocks()), (3, 160, 50));
        }
    }

    #[test]
    fn installed_data_is_never_selected_from_an_unrelated_device() {
        let other = disk("vd0", [0x91; 16], &[DATA]);
        let boot = disk("sda", BOOT.disk_guid, &[ESP, SYSTEM]);
        for order in [[other, boot], [boot, other]] {
            let selected = boot_disk::select(Some(BOOT), order).unwrap();
            assert_eq!(selected.data.err(), Some(SelectionError::DataNotFound));
            // The diagnostic remains useful for legacy installed layouts.
            assert_eq!(selected.partition.first_lba, SYSTEM.first_lba);
        }
    }

    #[test]
    fn duplicate_data_invalidates_only_the_opt_in_layout() {
        let extra = PartitionSpec {
            unique_guid: [0x66; 16],
            first_lba: 210,
            last_lba: 220,
            ..DATA
        };
        let boot = disk("sda", BOOT.disk_guid, &[ESP, SYSTEM, DATA, extra]);
        let selected = boot_disk::select(Some(BOOT), [boot]).unwrap();
        assert_eq!(selected.data.err(), Some(SelectionError::AmbiguousData));
        assert_eq!(selected.partition.first_lba, SYSTEM.first_lba);
    }

    #[test]
    fn missing_or_zero_boot_identity_never_scans_disks() {
        let cases = [
            None,
            Some(BootGptIdentity { disk_guid: [0; 16], ..BOOT }),
            Some(BootGptIdentity { partition_guid: [0; 16], ..BOOT }),
        ];
        for identity in cases {
            let devices = std::iter::from_fn(|| -> Option<BlockDeviceInfo> {
                panic!("an absent boot identity must not probe devices")
            });
            let error = boot_disk::select(identity, devices).err().unwrap();
            assert_eq!(error, SelectionError::MissingIdentity);
            assert_eq!(error.reason(), "no-boot-gpt");
        }
    }

    #[test]
    fn unknown_boot_disk_never_selects_another_gpt() {
        let other = disk("vd0", [0x91; 16], &[ESP, SYSTEM]);
        assert_eq!(
            boot_disk::select(Some(BOOT), [other]).err(),
            Some(SelectionError::DiskNotFound),
        );
    }

    #[test]
    fn invalid_boot_primary_gpt_never_falls_back_to_the_backup() {
        let boot = disk("sda", BOOT.disk_guid, &[ESP, SYSTEM]);
        block::change_on("sda", 1, 16, 1);
        assert!(matches!(gpt::read(boot), Err(gpt::GptError::InvalidHeaderCrc)));
        assert_eq!(
            boot_disk::select(Some(BOOT), [boot]).err(),
            Some(SelectionError::DiskNotFound),
        );
    }

    #[test]
    fn matching_disk_without_exact_boot_partition_is_rejected() {
        let boot = disk("sda", BOOT.disk_guid, &[PartitionSpec {
            unique_guid: [0x92; 16],
            ..ESP
        }, SYSTEM]);
        assert_eq!(
            boot_disk::select(Some(BOOT), [boot]).err(),
            Some(SelectionError::PartitionNotOnDisk),
        );
    }

    #[test]
    fn data_system_and_foreign_partition_uuid_are_not_boot_esp_identity() {
        for type_guid in [policy::DUNIT_DATA_TYPE_GUID, policy::DUNIT_SYSTEM_TYPE_GUID, FOREIGN] {
            let boot = disk("sda", BOOT.disk_guid, &[PartitionSpec { type_guid, ..ESP }, SYSTEM]);
            assert_eq!(
                boot_disk::select(Some(BOOT), [boot]).err(),
                Some(SelectionError::PartitionNotEsp),
            );
        }
    }

    #[test]
    fn data_and_foreign_partitions_do_not_substitute_for_system() {
        let boot = disk("sda", BOOT.disk_guid, &[ESP, DATA, PartitionSpec {
            type_guid: FOREIGN,
            ..SYSTEM
        }]);
        assert_eq!(
            boot_disk::select(Some(BOOT), [boot]).err(),
            Some(SelectionError::SystemNotFound),
        );
    }

    #[test]
    fn duplicate_disk_uuid_refuses_selection_even_with_only_one_esp_match() {
        let boot = disk("sda", BOOT.disk_guid, &[ESP, SYSTEM]);
        let duplicate = disk("vd0", BOOT.disk_guid, &[PartitionSpec {
            unique_guid: [0x92; 16],
            ..ESP
        }, SYSTEM]);
        for order in [[duplicate, boot], [boot, duplicate]] {
            assert_eq!(
                boot_disk::select(Some(BOOT), order).err(),
                Some(SelectionError::AmbiguousDisk),
            );
        }
    }

    #[test]
    fn boot_partition_uuid_on_another_disk_refuses_split_or_duplicated_identity() {
        let other = disk("vd0", [0x91; 16], &[ESP, SYSTEM]);
        for esp in [ESP, PartitionSpec { unique_guid: [0x92; 16], ..ESP }] {
            let boot = disk("sda", BOOT.disk_guid, &[esp, SYSTEM]);
            for order in [[other, boot], [boot, other]] {
                assert_eq!(
                    boot_disk::select(Some(BOOT), order).err(),
                    Some(SelectionError::PartitionOnAnotherDisk),
                );
            }
        }
    }

    #[test]
    fn two_dunit_system_partitions_on_the_boot_disk_are_ambiguous() {
        let boot = disk("sda", BOOT.disk_guid, &[ESP, SYSTEM, PartitionSpec {
            type_guid: policy::DUNIT_SYSTEM_TYPE_GUID,
            ..DATA
        }]);
        assert_eq!(
            boot_disk::select(Some(BOOT), [boot]).err(),
            Some(SelectionError::AmbiguousSystem),
        );
    }
}
