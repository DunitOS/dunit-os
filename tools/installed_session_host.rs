//! Exercise the real read-only System and installed-session boot-file checks.
use crate::boot_disk::SystemPartition;
use crate::drivers::block::{self, BlockDeviceInfo, BlockError};
use crate::dunitfs::{InstalledProfile, InstalledVolumes};
use crate::dunitfs_v3_host::{crc32, header, node, SECTOR, SECTORS};
use crate::gpt::Partition;
use crate::installed_session_contract::{verified_dwm_bytes, verified_init_bytes, MAX_INIT_FILE_BYTES};
use crate::memfs::MemFs;
use crate::vfs::{FileSystem, FileType, OpenFlags, VfsError};
use std::sync::Mutex;

const SYSTEM: usize = 17;
const DATA: usize = SYSTEM + SECTORS;
const BITMAP: usize = SECTORS.div_ceil(SECTOR * 8);
fn slot_sectors(version: u32) -> usize {
    BITMAP + if version == 3 { 512 } else { 32 }
}

fn content_start(version: u32) -> usize {
    2 + 2 * slot_sectors(version)
}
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

fn empty_slot(version: u32) -> Vec<u8> {
    let mut slot = vec![0; slot_sectors(version) * SECTOR];
    for block in 0..content_start(version) {
        slot[block / 8] |= 1 << (block % 8);
    }
    slot
}

fn publish(disk: &mut [u8], partition: usize, version: u32, slot: &[u8]) {
    let sb = header(version, 0, 1, crc32(slot));
    let first = partition * SECTOR;
    disk[first..first + SECTOR].copy_from_slice(&sb);
    disk[first + SECTOR..first + 2 * SECTOR].copy_from_slice(&sb);
    disk[first + 2 * SECTOR..first + 2 * SECTOR + slot.len()].copy_from_slice(slot);
}

fn fixture(system_version: u32, extra_assets: usize) -> (Vec<u8>, Vec<u8>) {
    let mut disk = vec![0; DEVICE.blocks as usize * SECTOR];
    let mut system = empty_slot(system_version);
    let content = content_start(system_version);
    for (index, directory) in DIRS.iter().enumerate() {
        node(&mut system, index, FileType::Directory, &directory[1..], &[]);
    }
    // Real v2 record checksums with non-sector-sized data at declared extents.
    for (i, (path, bytes)) in [(MARKER_PATH, MARKER), (INIT, b"example init".as_slice())].into_iter().enumerate() {
        let index = DIRS.len() + i;
        node(&mut system, index, FileType::File, &path[1..], &[(content + i, 1)]);
        let first = BITMAP * SECTOR + index * 256;
        let record = &mut system[first..first + 256];
        record[8..16].copy_from_slice(&(bytes.len() as u64).to_le_bytes());
        let hash = crc32(&record[..252]);
        record[252..].copy_from_slice(&hash.to_le_bytes());
        let offset = (SYSTEM + content + i) * SECTOR;
        disk[offset..offset + bytes.len()].copy_from_slice(bytes);
    }
    for i in 0..extra_assets {
        node(
            &mut system,
            DIRS.len() + 2 + i,
            FileType::File,
            &format!("system/share/asset-{i:03}"),
            &[],
        );
    }
    publish(&mut disk, SYSTEM, system_version, &system);
    let mut data = empty_slot(2);
    node(&mut data, 0, FileType::Directory, "users", &[]);
    node(&mut data, 1, FileType::Directory, "var", &[]);
    publish(&mut disk, DATA, 2, &data);
    (disk, system)
}

#[test]
fn session_uses_strict_mirrored_v2_system_and_never_opens_it_for_writes() {
    let _kernel = crate::KERNEL.lock().unwrap();
    let (disk, mut system) = fixture(2, 0);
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
    publish(&mut IMAGE.lock().unwrap(), SYSTEM, 2, &system);
    assert_eq!(load().err(), Some("system-degraded"));
    system[0] ^= 1;
    publish(&mut IMAGE.lock().unwrap(), SYSTEM, 2, &system);
    IMAGE.lock().unwrap()[(SYSTEM + 1) * SECTOR + 508] ^= 1;
    assert_eq!(load().err(), Some("system-filesystem"));
}

#[test]
fn session_v3_system_accepts_more_than_64_nodes_but_never_writes_or_recovers() {
    let _kernel = crate::KERNEL.lock().unwrap();
    let (disk, system) = fixture(3, 70);
    *IMAGE.lock().unwrap() = disk.clone();
    // No write-barrier policy is supplied. Immutable System itself needs
    // only reads, not the writable v3 Data admission contract.
    block::register_device(DEVICE, read, |_, _| unreachable!("immutable System must not write"));
    let load = || InstalledVolumes::load(selection(), InstalledProfile::SessionV1);
    let mut volumes = load().unwrap();
    let fs = &mut volumes.system;
    assert_eq!(verified_init_bytes(fs).unwrap(), b"example init");
    assert_eq!(fs.readdir("/system/share").unwrap().len(), 71);
    assert!(fs.stat("/system/share/asset-069").is_ok());
    assert_eq!(fs.open(INIT, OpenFlags::WRITE), Err(VfsError::PermissionDenied));
    assert_eq!(fs.truncate(INIT), Err(VfsError::PermissionDenied));
    assert_eq!(fs.mkdir("/system/share/new"), Err(VfsError::PermissionDenied));
    let handle = fs.open(INIT, OpenFlags::READ).unwrap();
    fs.fsync(handle).unwrap();
    fs.close(handle).unwrap();
    drop(volumes);
    assert_eq!(*IMAGE.lock().unwrap(), disk);

    {
        // Both v3 checkpoints are valid, with adjacent generations in
        // different slots. Data could recover this; System must not.
        let mut image = IMAGE.lock().unwrap();
        let header_at = (SYSTEM + 1) * SECTOR;
        image[header_at..header_at + SECTOR].copy_from_slice(&header(3, 1, 2, crc32(&system)));
        let slot_at = (SYSTEM + 2 + slot_sectors(3)) * SECTOR;
        image[slot_at..slot_at + system.len()].copy_from_slice(&system);
    }
    assert_eq!(load().err(), Some("system-degraded"));

    for corruption in 0..4 {
        let mut changed = system.clone();
        let expected = match corruption {
            0 => {
                // CRC-valid headers advertise an otherwise invalid bitmap.
                changed[0] ^= 1;
                "system-degraded"
            }
            1 => {
                // Checksums are correct but a node lacks a real parent.
                node(&mut changed, 140, FileType::File, "system/share/no-parent/asset", &[]);
                "system-degraded"
            }
            2 => {
                // Invalid record under a newly recomputed slot CRC.
                changed[BITMAP * SECTOR + 252] ^= 1;
                "system-degraded"
            }
            _ => "system-filesystem",
        };
        {
            let mut image = IMAGE.lock().unwrap();
            *image = disk.clone();
            publish(&mut image, SYSTEM, 3, &changed);
            if corruption == 3 {
                image[(SYSTEM + 1) * SECTOR + 508] ^= 1;
            }
        }
        assert_eq!(load().err(), Some(expected));
    }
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


#[test]
fn compact_boot_loads_only_the_bounded_system_compositor_after_both_markers() {
    let mut system = MemFs::without_base_dirs();
    for path in DIRS { system.mkdir(path).unwrap(); }
    system.add_file(MARKER_PATH, MARKER.to_vec());
    system.add_file(INIT, b"terminal init".to_vec());
    system.mkdir("/app").unwrap();
    system.add_file("/app/gui_server", b"archive decoy".to_vec());
    assert_eq!(verified_dwm_bytes(&mut system).err(), Some("session-dwm-layout"));
    system.add_file("/system/share/dunit-dwm.v1", b"DUNIT-DWM-V1\n".to_vec());
    assert_eq!(verified_dwm_bytes(&mut system).err(), Some("session-dwm-file"));
    system.add_file("/system/bin/gui_server", b"sealed System compositor".to_vec());
    assert_eq!(verified_dwm_bytes(&mut system).unwrap(), b"sealed System compositor");
    assert_eq!(verified_init_bytes(&mut system).unwrap(), b"terminal init");
    assert_eq!(system.stats().open_handles, 0);
}

#[test]
fn managed_root_marker_is_bounded_canonical_and_optional() {
    use crate::installed_session_contract::verified_managed_root;
    const PATH:&str=crate::dunitfs::MANAGED_ROOT_MARKER;
    let make=|| {
        let mut fs=MemFs::without_base_dirs();
        for path in DIRS{fs.mkdir(path).unwrap();}
        fs
    };
    let mut absent=make();
    assert_eq!(verified_managed_root(&mut absent).unwrap(),None);
    let mut valid=make();
    valid.add_file(PATH,b"DUNIT-MANAGED-ROOT-V1\nvar/pbc\n".to_vec());
    assert_eq!(verified_managed_root(&mut valid).unwrap().as_deref(),Some("var/pbc"));
    assert_eq!(valid.stats().open_handles,0);
    for marker in [
        b"wrong\nvar/pbc\n".as_slice(),
        b"DUNIT-MANAGED-ROOT-V1\n../var/pbc\n",
        b"DUNIT-MANAGED-ROOT-V1\nvar//pbc\n",
        b"DUNIT-MANAGED-ROOT-V1\n/var/pbc\n",
        b"DUNIT-MANAGED-ROOT-V1\nvar/pbc\nother\n",
        b"DUNIT-MANAGED-ROOT-V1\n\n",
    ]{
        let mut bad=make();
        bad.add_file(PATH,marker.to_vec());
        assert!(verified_managed_root(&mut bad).is_err());
        assert_eq!(bad.stats().open_handles,0);
    }
    let mut dir=make();dir.mkdir(PATH).unwrap();
    assert!(verified_managed_root(&mut dir).is_err());
    let mut oversized=make();oversized.add_file(PATH,vec![b'a';161]);
    assert!(verified_managed_root(&mut oversized).is_err());
}

#[test]
fn network_root_marker_is_exact_bounded_and_optional() {
    use crate::installed_session_contract::verified_network_root;
    const PATH: &str = crate::dunitfs::NETWORK_ROOT_MARKER;
    let make = || {
        let mut fs = MemFs::without_base_dirs();
        for path in DIRS { fs.mkdir(path).unwrap(); }
        fs
    };
    assert_eq!(verified_network_root(&mut make()), Ok(false));
    let mut valid = make();
    valid.add_file(PATH, b"DUNIT-INSTALLED-NETWORK-V1\n".to_vec());
    assert_eq!(verified_network_root(&mut valid), Ok(true));
    assert_eq!(valid.stats().open_handles, 0);
    for marker in [b"".as_slice(), b"DUNIT-INSTALLED-NETWORK-V1", b"DUNIT-INSTALLED-NETWORK-V1\nextra", b"wrong"] {
        let mut fs = make();
        fs.add_file(PATH, marker.to_vec());
        assert!(verified_network_root(&mut fs).is_err());
        assert_eq!(fs.stats().open_handles, 0);
    }
    let mut dir = make();
    dir.mkdir(PATH).unwrap();
    assert!(verified_network_root(&mut dir).is_err());
}


#[test]
fn optional_protected_dwm_layout_is_an_exact_existing_marker() {
    use crate::installed_session_contract::has_dwm_layout;
    const PATH:&str="/system/share/dunit-dwm.v1";
    let mut system=MemFs::without_base_dirs();
    for path in DIRS{system.mkdir(path).unwrap();}
    assert_eq!(has_dwm_layout(&mut system),Ok(false));
    system.add_file(PATH,b"DUNIT-DWM-V1\n".to_vec());
    assert_eq!(has_dwm_layout(&mut system),Ok(true));
    assert_eq!(system.stats().open_handles,0);
    let mut bad=MemFs::without_base_dirs();
    for path in DIRS{bad.mkdir(path).unwrap();}
    bad.add_file(PATH,b"DUNIT-DWM-V1\nextra".to_vec());
    assert_eq!(has_dwm_layout(&mut bad),Err("session-dwm-layout"));
    assert_eq!(bad.stats().open_handles,0);
}
