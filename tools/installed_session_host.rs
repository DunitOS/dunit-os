//! Exercise the real read-only System and installed-session boot-file checks.
use crate::boot_disk::SystemPartition;
use crate::drivers::block::{self, BlockDeviceInfo, BlockError};
use crate::dunitfs::{InstalledProfile, InstalledVolumes};
use crate::dunitfs_v3_host::{crc32, header, node, SECTOR, SECTORS};
use crate::gpt::Partition;
use crate::installed_session_contract::{verified_init_bytes, MAX_INIT_FILE_BYTES};
use crate::memfs::MemFs;
use crate::vfs::{FileSystem, FileType, OpenFlags, VfsError};
use std::sync::Mutex;

const SYSTEM: usize = 17;
const DATA: usize = SYSTEM + SECTORS;
const BITMAP: usize = SECTORS.div_ceil(SECTOR * 8);
const SLOT_SECTORS: usize = BITMAP + 32;
const CONTENT: usize = 2 + 2 * SLOT_SECTORS;
const DEVICE: BlockDeviceInfo = BlockDeviceInfo {
    name: "session-system-fixture",
    driver: "host-image",
    block_size: SECTOR,
    blocks: (DATA + SECTORS) as u64,
    readonly: false,
};
static IMAGE: Mutex<Vec<u8>> = Mutex::new(Vec::new());
const MARKER_PATH: &str = "/system/share/dunit-layout.v1";
const INIT: &str = "/system/bin/init";
const DIRS: &[&str] = &[
    "/dev", "/devices", "/persist", "/run", "/tmp", "/users", "/var", "/apps",
    "/system", "/system/bin", "/system/lib", "/system/services", "/system/share",
];
const MARKER: &[u8] = b"DUNIT-LAYOUT-V1\n";

fn read(lba: u64, buf: &mut [u8]) -> Result<usize, BlockError> {
    let first = lba as usize * SECTOR;
    buf.copy_from_slice(&IMAGE.lock().unwrap()[first..first + buf.len()]);
    Ok(buf.len())
}

fn selection() -> SystemPartition {
    let part = |start: usize| {
        let mut part = Partition::empty();
        part.first_lba = start as u64;
        part.last_lba = (start + SECTORS - 1) as u64;
        part
    };
    SystemPartition { device: DEVICE, partition: part(SYSTEM), data: Ok(part(DATA)) }
}

fn empty_slot() -> Vec<u8> {
    let mut slot = vec![0; SLOT_SECTORS * SECTOR];
    for block in 0..CONTENT {
        slot[block / 8] |= 1 << (block % 8);
    }
    slot
}

fn publish(disk: &mut [u8], partition: usize, slot: &[u8]) {
    let sb = header(2, 0, 1, crc32(slot));
    let first = partition * SECTOR;
    disk[first..first + SECTOR].copy_from_slice(&sb);
    disk[first + SECTOR..first + 2 * SECTOR].copy_from_slice(&sb);
    disk[first + 2 * SECTOR..first + 2 * SECTOR + slot.len()].copy_from_slice(slot);
}

fn fixture() -> (Vec<u8>, Vec<u8>) {
    let mut disk = vec![0; DEVICE.blocks as usize * SECTOR];
    let mut system = empty_slot();
    for (index, directory) in DIRS.iter().enumerate() {
        node(&mut system, index, FileType::Directory, &directory[1..], &[]);
    }
    // Real v2 record checksums with non-sector-sized data at declared extents.
    for (i, (path, bytes)) in [(MARKER_PATH, MARKER), (INIT, b"example init".as_slice())].into_iter().enumerate() {
        let index = DIRS.len() + i;
        node(&mut system, index, FileType::File, &path[1..], &[(CONTENT + i, 1)]);
        let first = BITMAP * SECTOR + index * 256;
        let record = &mut system[first..first + 256];
        record[8..16].copy_from_slice(&(bytes.len() as u64).to_le_bytes());
        let hash = crc32(&record[..252]);
        record[252..].copy_from_slice(&hash.to_le_bytes());
        let offset = (SYSTEM + CONTENT + i) * SECTOR;
        disk[offset..offset + bytes.len()].copy_from_slice(bytes);
    }
    publish(&mut disk, SYSTEM, &system);
    let mut data = empty_slot();
    node(&mut data, 0, FileType::Directory, "users", &[]);
    node(&mut data, 1, FileType::Directory, "var", &[]);
    publish(&mut disk, DATA, &data);
    (disk, system)
}

#[test]
fn session_uses_strict_mirrored_v2_system_and_never_opens_it_for_writes() {
    let _kernel = crate::KERNEL.lock().unwrap();
    let (disk, mut system) = fixture();
    *IMAGE.lock().unwrap() = disk;
    block::register_device(DEVICE, read, |_, _| unreachable!("read-only System probe must not write"));
    let load = || InstalledVolumes::load(selection(), InstalledProfile::SessionV1);
    let mut volumes = load().unwrap();
    assert_eq!(verified_init_bytes(&mut volumes.system).unwrap(), b"example init");
    assert_eq!(volumes.system.open(INIT, OpenFlags::WRITE), Err(VfsError::PermissionDenied));
    assert_eq!(volumes.system.truncate(INIT), Err(VfsError::PermissionDenied));
    assert!(volumes.system.stat("/app/init").is_err());
    drop(volumes);

    // Check an inconsistent CRC-valid live bitmap independently of header CRCs.
    system[0] ^= 1;
    publish(&mut IMAGE.lock().unwrap(), SYSTEM, &system);
    assert_eq!(load().err(), Some("system-degraded"));
    system[0] ^= 1;
    publish(&mut IMAGE.lock().unwrap(), SYSTEM, &system);
    IMAGE.lock().unwrap()[(SYSTEM + 1) * SECTOR + 508] ^= 1;
    assert_eq!(load().err(), Some("system-filesystem"));
}

#[test]
fn exact_marker_and_bounded_regular_init_are_required_without_archive_fallback() {
    let make = |marker: &[u8]| {
        let mut fs = MemFs::without_base_dirs();
        for path in DIRS { fs.mkdir(path).unwrap(); }
        fs.mkdir("/app").unwrap();
        fs.add_file("/app/init", b"legacy archive image".to_vec());
        fs.add_file(MARKER_PATH, marker.to_vec());
        fs
    };
    let mut missing = make(MARKER);
    assert_eq!(verified_init_bytes(&mut missing).err(), Some("session-init-file"));
    missing.mkdir(INIT).unwrap();
    assert_eq!(verified_init_bytes(&mut missing).err(), Some("session-init-file"));

    for bytes in [vec![], vec![0x42; MAX_INIT_FILE_BYTES + 1]] {
        let mut fs = make(MARKER);
        fs.add_file(INIT, bytes);
        assert_eq!(verified_init_bytes(&mut fs).err(), Some("session-init-file"));
    }
    let mut wrong = make(b"DUNIT-LAYOUT-V2\n");
    wrong.add_file(INIT, b"disk".to_vec());
    assert_eq!(verified_init_bytes(&mut wrong).err(), Some("system-layout"));

    let mut good = make(MARKER);
    good.add_file(INIT, b"disk".to_vec());
    assert_eq!(verified_init_bytes(&mut good).unwrap(), b"disk");
    assert_eq!(good.stats().open_handles, 0);
}
