//! Test-only GPT image using the actual kernel writer, never a device.
#![allow(dead_code)]
use std::{fs, path::Path};

mod drivers {
    pub mod block {
        use std::{cell::RefCell, collections::BTreeMap, fs::OpenOptions,
                  io::{self, Seek, SeekFrom, Write}, path::Path};
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum BlockError { Io }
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
        pub fn read_block(name: &str, lba: u64, buf: &mut [u8]) -> Result<usize, BlockError> {
            if name != "pbc disposable fixture" || lba >= super::super::BLOCKS || buf.len() != 512 {
                return Err(BlockError::Io);
            }
            DISK.with_borrow(|disk| {
                buf.copy_from_slice(disk.get(&lba).ok_or(BlockError::Io)?);
                Ok(buf.len())
            })
        }
        pub fn write_block(name: &str, lba: u64, buf: &[u8]) -> Result<usize, BlockError> {
            if name != "pbc disposable fixture" || lba >= super::super::BLOCKS || buf.len() != 512 {
                return Err(BlockError::Io);
            }
            DISK.with_borrow_mut(|disk| disk.insert(lba, buf.to_vec()));
            Ok(buf.len())
        }
        pub fn export(path: &Path) -> io::Result<()> {
            let mut file = OpenOptions::new().create_new(true).write(true).open(path)?;
            if !file.metadata()?.is_file() {
                return Err(io::Error::other("not a regular fixture"));
            }
            file.set_len(super::super::BLOCKS * 512)?;
            DISK.with_borrow(|disk| -> io::Result<()> {
                for (&lba, bytes) in disk {
                    file.seek(SeekFrom::Start(lba * 512))?;
                    file.write_all(bytes)?;
                }
                Ok(())
            })?;
            file.sync_all()
        }
    }
}

#[path = "../../../kernel/src/storage/gpt.rs"]
mod gpt;
#[path = "../../../kernel/src/storage/policy.rs"]
mod policy;
use drivers::block::{self, BlockDeviceInfo};
use gpt::PartitionSpec;

// Exact stock Minimal 192 MiB installed geometry, not production partition logic.
const BLOCKS: u64 = 192 * 2048;
const GUID: [u8; 16] = [0x61; 16];
const LAYOUT: [PartitionSpec<'static>; 3] = [
    PartitionSpec { type_guid: policy::ESP_TYPE_GUID, unique_guid: [0x62; 16],
                    first_lba: 2048, last_lba: 145 * 2048 - 1,
                    attributes: 0, name: "DUNIT-ESP" },
    PartitionSpec { type_guid: policy::DUNIT_SYSTEM_TYPE_GUID, unique_guid: [0x63; 16],
                    first_lba: 145 * 2048, last_lba: 177 * 2048 - 1,
                    attributes: 0, name: "DUNIT-SYSTEM" },
    PartitionSpec { type_guid: policy::DUNIT_DATA_TYPE_GUID, unique_guid: [0x64; 16],
                    first_lba: 177 * 2048, last_lba: BLOCKS - 34,
                    attributes: 0, name: "DUNIT-DATA" },
];

fn main() {
    let args: Vec<_> = std::env::args_os().collect();
    assert_eq!(args.len(), 2, "usage: gpt_fixture NEW_ABSOLUTE_IMAGE");
    let path = Path::new(&args[1]);
    assert!(path.is_absolute(), "use absolute path to new regular image");
    let parent = fs::canonicalize(path.parent().expect("parent")).expect("existing parent");
    assert!(!parent.starts_with("/dev"), "physical/device paths are forbidden");
    let device = BlockDeviceInfo { block_size: 512, blocks: BLOCKS,
                                  name: "pbc disposable fixture", readonly: false };
    gpt::write(device, GUID, &LAYOUT).expect("kernel GPT writer");
    gpt::verify_written_layout(device, GUID, &LAYOUT, gpt::GPT_ENTRY_COUNT)
        .expect("kernel GPT readback");
    block::export(path).expect("exclusive new regular image");
}
