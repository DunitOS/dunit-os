//! Exercise the v3 wire format through the real kernel DunitFS and VFS backend.

use crate::drivers::block::{self, BlockDeviceInfo, BlockError, WriteBarrier};
use crate::dunitfs::{self, DunitFs, DunitFsError, FsckVerdict};
use crate::vfs::{DirEntry, FileSystem, FileType, OpenFlags as F, VfsError as E};
use std::sync::Mutex;

pub(super) const SECTOR: usize = 512;
pub(super) const PART_START: usize = 13;
pub(super) const SECTORS: usize = 8195;
const V3_NODES: usize = 1024;
const RECORD: usize = 256;
const BITMAP: usize = SECTORS.div_ceil(SECTOR * 8);
pub(super) const SLOT_SECTORS: usize = BITMAP + V3_NODES * RECORD / SECTOR;
pub(super) const DATA: usize = 2 + 2 * SLOT_SECTORS;
const DEVICE: BlockDeviceInfo = BlockDeviceInfo {
    name: "dunitfs-v3-fixture",
    driver: "memory",
    block_size: SECTOR,
    blocks: (PART_START + SECTORS) as u64,
    readonly: false,
};

struct Disk {
    bytes: Vec<u8>,
    writes: Vec<(usize, usize)>,
    short_lba: Option<usize>,
    barriers: usize,
    fail_barrier: bool,
}
static DISK: Mutex<Disk> = Mutex::new(Disk {
    bytes: Vec::new(),
    writes: Vec::new(),
    short_lba: None,
    barriers: 0,
    fail_barrier: false,
});

fn read(lba: u64, buf: &mut [u8]) -> Result<usize, BlockError> {
    let start = lba as usize * SECTOR;
    buf.copy_from_slice(&DISK.lock().unwrap().bytes[start..start + buf.len()]);
    Ok(buf.len())
}

fn write(lba: u64, buf: &[u8]) -> Result<usize, BlockError> {
    let lba = lba as usize;
    let mut disk = DISK.lock().unwrap();
    let len = if disk.short_lba == Some(lba) {
        disk.short_lba = None;
        96
    } else {
        buf.len()
    };
    let start = lba * SECTOR;
    disk.bytes[start..start + len].copy_from_slice(&buf[..len]);
    disk.writes.push((lba, len));
    Ok(len)
}

fn barrier() -> Result<(), BlockError> {
    let mut disk = DISK.lock().unwrap();
    disk.barriers += 1;
    if std::mem::take(&mut disk.fail_barrier) {
        Err(BlockError::Io)
    } else {
        Ok(())
    }
}

// Fixture builder independent of the kernel parser and serializer.
pub(super) fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320 & 0u32.wrapping_sub(crc & 1));
        }
    }
    !crc
}

fn crc_tail(bytes: &mut [u8]) {
    let last = bytes.len() - 4;
    let crc = crc32(&bytes[..last]);
    bytes[last..].copy_from_slice(&crc.to_le_bytes());
}

fn set_allocated(slot: &mut [u8], block: usize) {
    slot[block / 8] |= 1 << (block % 8);
}

pub(super) fn empty() -> Vec<u8> {
    let mut slot = vec![0; SLOT_SECTORS * SECTOR];
    for block in 0..DATA {
        set_allocated(&mut slot, block);
    }
    slot
}

pub(super) fn node(slot: &mut [u8], index: usize, kind: FileType, path: &str, extents: &[(usize, usize)]) {
    for &(start, len) in extents {
        for block in start..start + len {
            set_allocated(slot, block);
        }
    }
    let off = BITMAP * SECTOR + index * RECORD;
    let record = &mut slot[off..off + RECORD];
    record[0] = 1;
    record[1] = if kind == FileType::Directory { 2 } else { 1 };
    record[2..4].copy_from_slice(&0o644u16.to_le_bytes());
    record[4] = extents.len() as u8;
    let size = extents.iter().map(|(_, len)| len * SECTOR).sum::<usize>() as u64;
    record[8..16].copy_from_slice(&size.to_le_bytes());
    for (i, &(start, len)) in extents.iter().enumerate() {
        let off = 32 + 16 * i;
        record[off..off + 8].copy_from_slice(&(start as u64).to_le_bytes());
        record[off + 8..off + 16].copy_from_slice(&(len as u64).to_le_bytes());
    }
    record[128..130].copy_from_slice(&(path.len() as u16).to_le_bytes());
    record[132..132 + path.len()].copy_from_slice(path.as_bytes());
    crc_tail(record);
}

pub(super) fn header(version: u32, slot: usize, generation: u64, hash: u32) -> [u8; SECTOR] {
    let nodes = if version == 3 { V3_NODES } else { 64 };
    let slot_blocks = BITMAP + nodes * RECORD / SECTOR;
    let mut header = [0; SECTOR];
    header[..8].copy_from_slice(if version == 3 { b"DUNITFS3" } else { b"DUNITFS2" });
    for (offset, value) in [
        (8, version), (12, SECTOR as u32), (32, slot as u32),
        (36, nodes as u32), (40, RECORD as u32), (44, BITMAP as u32),
        (48, slot_blocks as u32), (52, 6), (56, 120), (88, hash),
    ] {
        header[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    for (offset, value) in [
        (16, SECTORS as u64), (24, generation), (64, 2),
        (72, (2 + slot_blocks) as u64), (80, (2 + 2 * slot_blocks) as u64),
    ] {
        header[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
    }
    crc_tail(&mut header);
    header
}

fn publish(disk: &mut Disk, copy: usize, slot_index: usize, generation: u64, slot: &[u8]) {
    let start = (PART_START + 2 + slot_index * SLOT_SECTORS) * SECTOR;
    disk.bytes[start..start + slot.len()].copy_from_slice(slot);
    set_header(disk, copy, header(3, slot_index, generation, crc32(slot)));
}

fn set_header(disk: &mut Disk, copy: usize, head: [u8; SECTOR]) {
    let start = (PART_START + copy) * SECTOR;
    disk.bytes[start..start + SECTOR].copy_from_slice(&head);
}

fn init(primary: &[u8], alternate: Option<(u64, &[u8])>) {
    block::register_device_with_write_barrier(DEVICE, read, write, WriteBarrier::OnWrite);
    let mut disk = DISK.lock().unwrap();
    disk.bytes = vec![0; DEVICE.blocks as usize * SECTOR];
    disk.writes.clear();
    disk.short_lba = None;
    disk.barriers = 0;
    disk.fail_barrier = false;
    publish(&mut disk, 0, 0, 10, primary);
    if let Some((generation, backup)) = alternate {
        publish(&mut disk, 1, 1, generation, backup);
    } else {
        set_header(&mut disk, 1, header(3, 0, 10, crc32(primary)));
    }
}

fn load() -> Result<DunitFs, DunitFsError> {
    DunitFs::load_installed_data(DEVICE, PART_START as u64, SECTORS as u64)
}

fn fsck() -> dunitfs::FsckVerdict {
    dunitfs::fsck(DEVICE, PART_START as u64, SECTORS as u64).unwrap().verdict
}

fn no_mount(error: DunitFsError) {
    assert_eq!(load().err(), Some(error));
    assert!(DISK.lock().unwrap().writes.is_empty());
}

#[test]
fn lists_thousand_and_full_table_preserves_handle_identity() {
    let _kernel = crate::KERNEL.lock().unwrap();
    let mut slot = empty();
    // Put the parent at the end so validation cannot rely on table order.
    node(&mut slot, 1023, FileType::Directory, "scale", &[]);
    for i in 0..1000 {
        node(&mut slot, i, FileType::File, &format!("scale/f{i:04}"), &[]);
    }
    init(&slot, None);
    assert!(fsck() == FsckVerdict::Clean);
    let mut fs = load().unwrap();
    let mut entries = vec![DirEntry::empty(); V3_NODES];
    let dir = fs.cap_open("scale", F::READ_WRITE).unwrap();
    let file = fs.cap_child(dir, "f0999", F::READ_WRITE).unwrap();
    for wanted in [1000, 1022, 1023] {
        let previous = fs.readdir_into("scale", &mut entries).unwrap();
        for i in previous..wanted {
            fs.create(&format!("scale/f{i:04}")).unwrap();
        }
        let count = fs.readdir_into("scale", &mut entries).unwrap();
        assert_eq!(count, wanted);
        assert_eq!(fs.readdir("scale").unwrap(), entries[..count]);
        assert_eq!(fs.cap_readdir(dir).unwrap(), entries[..count]);
        assert!(entries[..count].iter().enumerate().all(|(i, entry)| {
            entry.name() == format!("f{i:04}") && entry.file_type == FileType::File
        }));
    }
    let create = F::from_bits(F::CREATE.bits() | F::READ_WRITE.bits());
    assert_eq!(fs.open("scale/no-room", create), Err(E::NoSpace));
    assert_eq!(fs.cap_create_child(dir, "no-room", FileType::File, F::READ_WRITE), Err(E::NoSpace));
    assert_eq!(fs.rename("scale", "scale/nested"), Err(E::InvalidPath));
    fs.rename("scale", "moved").unwrap();
    assert_eq!(fs.cap_readdir(dir).unwrap().len(), 1023);
    assert!(fs.stat("moved/f0999").is_ok());
    fs.write(file, b"still the original file").unwrap();
    fs.fsync(file).unwrap();
    let original_identity = fs.cache_identity(file).unwrap();
    fs.cap_remove(file).unwrap();
    assert_eq!(fs.stat_handle(file), Err(E::InvalidDescriptor));
    let replacement = fs.cap_create_child(dir, "f0999", FileType::File, F::READ_WRITE).unwrap();
    assert_ne!(replacement, file);
    assert_ne!(fs.cache_identity(replacement), Some(original_identity));
    assert_eq!(fs.stat_handle(replacement).unwrap().size, 0);
    drop(fs);
    assert!(fsck() == FsckVerdict::Clean);
    assert_eq!(load().unwrap().readdir("moved").unwrap().len(), 1023);
}

#[test]
fn rejects_header_conflicts_and_unvalidated_alternate_without_writing() {
    let _kernel = crate::KERNEL.lock().unwrap();
    let clean = empty();
    // Independently valid v2 and v3 slot locations, one partition.
    init(&clean, None);
    {
        let mut disk = DISK.lock().unwrap();
        let start = (PART_START + 2 + BITMAP + 32) * SECTOR;
        let old_slot = vec![0; (BITMAP + 32) * SECTOR];
        disk.bytes[start..start + old_slot.len()].copy_from_slice(&old_slot);
        set_header(&mut disk, 0, header(2, 1, 9, crc32(&old_slot)));
        // Publish a v3 slot that doesn't overlap that v2 slot.
        publish(&mut disk, 1, 1, 10, &clean);
    }
    no_mount(DunitFsError::CorruptMetadata);
    assert!(fsck() == FsckVerdict::Unrecoverable);

    init(&clean, Some((10, &clean)));
    no_mount(DunitFsError::CorruptMetadata);
    assert!(fsck() == FsckVerdict::Unrecoverable);

    // Two well-formed headers still need to describe a possible v3
    // checkpoint history: immediate predecessor in the opposing slot.
    init(&clean, Some((8, &clean)));
    no_mount(DunitFsError::CorruptMetadata);
    assert!(fsck() == FsckVerdict::Unrecoverable);
    init(&clean, None);
    set_header(&mut DISK.lock().unwrap(), 1, header(3, 0, 9, crc32(&clean)));
    no_mount(DunitFsError::CorruptMetadata);
    assert!(fsck() == FsckVerdict::Unrecoverable);

    for offset in [8, 36, 44, 48, 60, 64, 72, 80] {
        init(&clean, None);
        let mut primary = header(3, 0, 10, crc32(&clean));
        primary[offset] ^= 0x80;
        crc_tail(&mut primary);
        set_header(&mut DISK.lock().unwrap(), 0, primary);
        no_mount(DunitFsError::CorruptMetadata);
    }

    // Distinct valid publications load newest. A readable prior generation
    // remains diagnostic-only if either advertised publication is rejected.
    init(&clean, Some((9, &clean)));
    assert!(load().is_ok());
    for bad_slot in [0, 1] {
        init(&clean, Some((9, &clean)));
        let start = (PART_START + 2 + bad_slot * SLOT_SECTORS) * SECTOR;
        DISK.lock().unwrap().bytes[start] ^= 1;
        no_mount(DunitFsError::CorruptMetadata);
        assert!(fsck() == FsckVerdict::Degraded);
    }
}

#[test]
fn rejects_bad_paths_extents_and_allocation_even_with_valid_crcs() {
    let _kernel = crate::KERNEL.lock().unwrap();
    let clean = empty();
    for path in ["bad//child", "bad/./child", "bad/../child", "missing/parent", "nul\0name", "/absolute"] {
        let mut bad = clean.clone();
        node(&mut bad, 0, FileType::File, path, &[]);
        init(&bad, Some((9, &clean)));
        no_mount(DunitFsError::CorruptMetadata);
    }
    for (first, second) in [
        (vec![(DATA, 2), (DATA + 1, 1)], None),
        (vec![(DATA, 2)], Some(("two", vec![(DATA + 1, 1)]))),
        (vec![], Some(("one", vec![]))),
        (vec![], Some(("one/child", vec![]))),
        (vec![(DATA - 1, 1)], None),
    ] {
        let mut bad = clean.clone();
        node(&mut bad, 0, FileType::File, "one", &first);
        if let Some((path, extents)) = second {
            node(&mut bad, 1, FileType::File, path, &extents);
        }
        init(&bad, Some((9, &clean)));
        no_mount(DunitFsError::CorruptMetadata);
    }
    let mut file = clean;
    node(&mut file, 0, FileType::File, "one", &[(DATA + 1, 9)]);
    for bit in [0, DATA - 1, DATA, DATA + 1, DATA + 9, SECTORS - 1] {
        let mut bad = file.clone();
        bad[bit / 8] ^= 1 << (bit % 8);
        init(&bad, Some((9, &file)));
        no_mount(DunitFsError::InvalidAllocationBitmap);
        assert!(fsck() == FsckVerdict::Degraded);
    }
    // Bitmap padding beyond the partition is not an allocation.
    set_allocated(&mut file, SECTORS);
    init(&file, None);
    assert!(load().is_ok());
}

#[test]
fn shrink_and_reallocate_keep_exact_bitmap_bytes_and_payloads() {
    let _kernel = crate::KERNEL.lock().unwrap();
    let mut slot = empty();
    let original = [(DATA, 29), (4093, 35), (SECTORS - 19, 19)];
    let neighbors = [(DATA + 29, 1), (4092, 1), (4128, 1), (SECTORS - 20, 1)];
    node(&mut slot, 0, FileType::File, "file", &original);
    node(&mut slot, 1, FileType::File, "neighbors", &neighbors);
    node(&mut slot, 2, FileType::File, "probe", &[]);
    // Padding adjacent to the last released sector must not be changed.
    set_allocated(&mut slot, SECTORS);
    init(&slot, None);

    let size = 8 * SECTOR + 7;
    let prefix: Vec<_> = (0..size).map(|i| (i % 251) as u8).collect();
    let adjacent = [0x73; 4 * SECTOR];
    {
        let mut disk = DISK.lock().unwrap();
        let start = (PART_START + DATA) * SECTOR;
        disk.bytes[start..start + size].copy_from_slice(&prefix);
        for (start, _) in neighbors {
            let start = (PART_START + start) * SECTOR;
            disk.bytes[start..start + SECTOR].fill(0x73);
        }
    }

    let assert_bitmap = |expected: &[u8]| {
        let disk = DISK.lock().unwrap();
        let partition = &disk.bytes[PART_START * SECTOR..];
        let header = partition[..2 * SECTOR]
            .chunks_exact(SECTOR)
            .max_by_key(|head| u64::from_le_bytes(head[24..32].try_into().unwrap()))
            .unwrap();
        let active = u32::from_le_bytes(header[32..36].try_into().unwrap()) as usize;
        let start = (2 + active * SLOT_SECTORS) * SECTOR;
        let image = &partition[start..start + SLOT_SECTORS * SECTOR];
        assert_eq!(
            crc32(image),
            u32::from_le_bytes(header[88..92].try_into().unwrap())
        );
        assert_eq!(&image[..BITMAP * SECTOR], expected);
    };
    let mut expected = slot[..BITMAP * SECTOR].to_vec();
    let mut fs = load().unwrap();
    let file = fs.open("file", F::READ_WRITE).unwrap();
    assert_eq!(fs.ftruncate_handle(file, size as u64), Ok(()));
    for (start, len) in [(DATA + 9, 20), original[1], original[2]] {
        for bit in start..start + len {
            expected[bit / 8] &= !(1 << (bit % 8));
        }
    }
    assert_bitmap(&expected);

    let payload: Vec<_> = (0..20 * SECTOR).map(|i| (i % 239) as u8).collect();
    let probe = fs.open("probe", F::READ_WRITE).unwrap();
    assert_eq!(fs.write(probe, &payload), Ok(payload.len()));
    fs.close(probe).unwrap();
    fs.close(file).unwrap();
    for bit in DATA + 9..DATA + 29 {
        set_allocated(&mut expected, bit);
    }
    assert_bitmap(&expected);
    drop(fs);
    assert!(fsck() == FsckVerdict::Clean);

    let mut fs = load().unwrap();
    for (path, expected) in [
        ("file", prefix.as_slice()),
        ("probe", &payload),
        ("neighbors", &adjacent),
    ] {
        let f = fs.open(path, F::READ).unwrap();
        let mut actual = vec![0x51; expected.len() + 1];
        assert_eq!(fs.read(f, &mut actual), Ok(expected.len()), "{path}");
        assert_eq!(&actual[..expected.len()], expected, "{path}");
        assert_eq!(actual[expected.len()], 0x51);
        fs.close(f).unwrap();
    }
}

#[test]
fn failed_publication_fences_freed_blocks_through_repeated_write_faults() {
    let _kernel = crate::KERNEL.lock().unwrap();
    for short_lba in [PART_START, PART_START + 1, PART_START + 2 + SLOT_SECTORS] {
        let mut slot = empty();
        node(&mut slot, 0, FileType::File, "old", &[(DATA, 1)]);
        node(&mut slot, 1, FileType::File, "next", &[]);
        init(&slot, None);
        let offset = (PART_START + DATA) * SECTOR;
        DISK.lock().unwrap().bytes[offset..offset + SECTOR].fill(0xa6);
        let mut fs = load().unwrap();
        let next = fs.open("next", F::READ_WRITE).unwrap();
        DISK.lock().unwrap().short_lba = Some(short_lba);
        assert_eq!(fs.remove("old"), Err(E::IoError));
        let writes_after_fault = DISK.lock().unwrap().writes.len();
        assert_eq!(fs.write(next, b"new"), Err(E::IoError));
        assert_eq!(fs.ftruncate_handle(next, SECTOR as u64), Err(E::IoError));
        assert_eq!(fs.rename("next", "changed"), Err(E::IoError));
        {
            let disk = DISK.lock().unwrap();
            assert_eq!(disk.writes.len(), writes_after_fault);
            assert!(disk.bytes[offset..offset + SECTOR].iter().all(|&b| b == 0xa6));
        }
        // Retry the same failed step, not a new generation or a different
        // slot. In particular a torn mirror does not restart publication.
        DISK.lock().unwrap().short_lba = Some(short_lba);
        assert_eq!(fs.fsync(next), Err(E::IoError));
        assert_eq!(fs.write(next, b"again"), Err(E::IoError));
        fs.fsync(next).unwrap();
        assert_eq!(fs.write(next, b"new"), Ok(3));
        fs.close(next).unwrap();
        drop(fs);
        assert!(fsck() == FsckVerdict::Clean);
        let mut reopened = load().unwrap();
        assert_eq!(reopened.stat("old"), Err(E::NotFound));
        let next = reopened.open("next", F::READ).unwrap();
        let mut out = [0; 3];
        assert_eq!(reopened.read(next, &mut out), Ok(3));
        assert_eq!(&out, b"new");
    }
}

#[test]
fn disk_full_is_explicit_and_unrepresentable_names_are_not_truncated() {
    let _kernel = crate::KERNEL.lock().unwrap();
    let mut slot = empty();
    node(&mut slot, 0, FileType::File, "filled", &[(DATA, SECTORS - DATA)]);
    let long = "é".repeat(34);
    node(&mut slot, 1, FileType::File, &long, &[]);
    init(&slot, None);
    let mut fs = load().unwrap();
    let file = fs.open(&long, F::READ_WRITE).unwrap();
    assert_eq!(fs.write(file, b"no sector free"), Err(E::NoSpace));
    assert_eq!(fs.ftruncate_handle(file, 1), Err(E::NoSpace));
    assert_eq!(fs.stat_handle(file).unwrap().size, 0);
    assert_eq!(fs.readdir(""), Err(E::FileTooBig));
    let mut entries = [DirEntry::empty(); 2];
    assert_eq!(fs.readdir_into("", &mut entries), Err(E::FileTooBig));
    let dir = fs.cap_open("", F::READ).unwrap();
    assert_eq!(fs.cap_readdir(dir), Err(E::FileTooBig));
    assert!(DISK.lock().unwrap().writes.is_empty());
}

#[test]
fn installed_session_aliases_share_the_pinned_data_backend() {
    use crate::{memfs::MemFs, sync::SpinLock, vfs::VirtualFileSystem};
    use std::sync::Arc;

    let _kernel = crate::KERNEL.lock().unwrap();
    init(&empty(), None);
    let mut fs = load().unwrap();
    let writes_before = DISK.lock().unwrap().writes.len();
    assert_eq!(fs.pin_installed_anchors(), Err(DunitFsError::CorruptMetadata));
    assert_eq!(DISK.lock().unwrap().writes.len(), writes_before);
    // Failing validation and the old installed profile never pin ordinary
    // top-level names, even on a v3 Data volume.
    fs.mkdir("users").unwrap();
    fs.rename("users", "retired").unwrap();
    fs.remove_dir("retired").unwrap();

    fs.mkdir("users").unwrap();
    fs.mkdir("var").unwrap();
    fs.mkdir("users/child").unwrap();
    fs.mkdir("var2").unwrap();
    fs.create("var2/not-an-alias").unwrap();
    let writes_before = DISK.lock().unwrap().writes.len();
    fs.pin_installed_anchors().unwrap();
    assert_eq!(DISK.lock().unwrap().writes.len(), writes_before);
    let data = Arc::new(SpinLock::new(fs));
    let mut system = MemFs::without_base_dirs();
    system.add_file("root-proof", b"installed".to_vec());
    let system = Arc::new(SpinLock::new(system));

    let mut vfs = VirtualFileSystem::new();
    let mut archive = MemFs::without_base_dirs();
    archive.add_file("archive-proof", b"archive".to_vec());
    vfs.mount("/", Arc::new(SpinLock::new(archive))).unwrap();
    // Existing /dev mount is retained, no broader alias is installed.
    let mut dev = MemFs::without_base_dirs();
    dev.add_file("unchanged", b"dev".to_vec());
    vfs.mount("/dev", Arc::new(SpinLock::new(dev))).unwrap();
    let pending = vfs.open("/archive-proof", F::READ).unwrap();
    assert_eq!(vfs.publish_installed_session(system.clone(), data.clone()), Err(E::Busy));
    assert_eq!(vfs.stat_at("/", "/root-proof").err(), Some(E::NotFound));
    vfs.close(pending).unwrap();
    vfs.publish_installed_session(system, data).unwrap();
    assert!(vfs.stat_at("/", "/root-proof").is_ok());
    assert!(vfs.stat_at("/", "/dev/unchanged").is_ok());
    assert_eq!(vfs.stat_at("/", "/devices/unchanged").err(), Some(E::NotFound));
    assert_eq!(vfs.stat_at("/", "/var2/not-an-alias").err(), Some(E::NotFound));

    let users = vfs.open_capability("/", "/users", F::READ_WRITE).unwrap();
    let same = vfs.open_capability("/", "/persist/users", F::READ_WRITE).unwrap();
    let var = vfs.open_capability("/", "/var", F::READ_WRITE).unwrap();
    let root = vfs.open_capability("/", "/persist", F::READ_WRITE).unwrap();
    assert_eq!(users.relation(&same), Ok(dunit_file_cap_abi::Relation::Same));
    assert_eq!(root.relation(&users), Ok(dunit_file_cap_abi::Relation::SourceAncestor));
    let writes_before = DISK.lock().unwrap().writes.len();
    assert_eq!(vfs.rename_at("/", "/users", "/persist/moved"), Err(E::PermissionDenied));
    assert_eq!(vfs.remove_dir_at("/", "/persist/var"), Err(E::PermissionDenied));
    assert_eq!(same.move_to(&var, "moved"), Err(E::PermissionDenied));
    assert_eq!(var.remove(), Err(E::PermissionDenied));
    assert_eq!(DISK.lock().unwrap().writes.len(), writes_before);

    vfs.create_at("/", "/users/child/data").unwrap();
    vfs.rename_at("/", "/persist/users/child/data", "/var/persisted").unwrap();
    assert_eq!(vfs.stat_at("/", "/users/child/data").err(), Some(E::NotFound));
    assert!(vfs.stat_at("/", "/persist/var/persisted").is_ok());
    vfs.create_at("/", "/run/only-run").unwrap();
    assert_eq!(vfs.stat_at("/", "/tmp/only-run").err(), Some(E::NotFound));
    assert_eq!(vfs.stat_at("/", "/persist/only-run").err(), Some(E::NotFound));
}

#[test]
fn shared_snapshot_checker_preserves_v3_torn_publication_and_readonly_verdicts() {
    let _kernel = crate::KERNEL.lock().unwrap();
    let mut clean = empty();
    node(&mut clean, 0, FileType::Directory, "root", &[]);
    node(&mut clean, 1, FileType::File, "root/a", &[(DATA,1)]);
    for case in 0..4 {
        init(&clean, if case == 0 { None } else { Some((9,&clean)) });
        if case == 2 {
            let at = (PART_START+2)*SECTOR;
            DISK.lock().unwrap().bytes[at] ^= 1;
        }
        if case == 3 {
            let mut disk = DISK.lock().unwrap();
            disk.bytes[PART_START*SECTOR] ^= 1;
            disk.bytes[(PART_START+1)*SECTOR] ^= 1;
        }
        let before = DISK.lock().unwrap().bytes.clone();
        let actual = dunitfs::fsck(DEVICE, PART_START as u64, SECTORS as u64).unwrap();
        let readonly = crate::dunitfs_readonly::check_partition_snapshot(&before[PART_START*SECTOR..]).unwrap();
        assert_eq!((actual.primary_ok,actual.backup_ok,actual.slot_crc_ok,actual.generation,actual.nodes_total,actual.nodes_ok,actual.nodes_corrupt,actual.duplicate_paths,actual.extent_errors,actual.bitmap_errors,actual.verdict.code()),
            (readonly.primary_ok,readonly.backup_ok,readonly.slot_crc_ok,readonly.generation,readonly.nodes_total,readonly.nodes_ok,readonly.nodes_corrupt,readonly.duplicate_paths,readonly.extent_errors,readonly.bitmap_errors,readonly.verdict.code()));
        assert_eq!(actual.verdict.code(), [0,1,1,2][case]);
        let disk = DISK.lock().unwrap();
        assert_eq!(disk.bytes,before);
        assert!(disk.writes.is_empty());
    }
}

// A real short data transfer may change a successful prefix, but an error
// returns before set_written_size marks metadata dirty. Ordering those writes
// is independent of writing another slot/header, including after failed sync.
#[test]
fn partial_payload_error_requires_retryable_ordering_without_new_generation() {
    let _kernel = crate::KERNEL.lock().unwrap();
    let mut slot = empty();
    node(&mut slot, 0, FileType::File, "file", &[(DATA, 2)]);
    for close_first in [false, true] {
        init(&slot, None);
        block::register_device_with_write_barrier(DEVICE, read, write, WriteBarrier::Explicit(barrier));
        let start = (PART_START + DATA) * SECTOR;
        DISK.lock().unwrap().bytes[start..start + 2 * SECTOR].fill(0x41);
        let mut fs = load().unwrap();
        let file = fs.open("file", F::READ_WRITE).unwrap();
        fs.fsync(file).unwrap();
        assert_eq!(DISK.lock().unwrap().barriers, 0);
        fs.seek(file, (SECTOR - 1) as i64, 0).unwrap();
        DISK.lock().unwrap().short_lba = Some(PART_START + DATA + 1);
        assert_eq!(fs.write(file, b"XY"), Err(E::IoError));
        assert_eq!(fs.seek(file, 0, 1), Ok((SECTOR - 1) as u64));
        assert_eq!(fs.stat_handle(file).unwrap().size, 2 * SECTOR);
        {
            let mut disk = DISK.lock().unwrap();
            assert_eq!(disk.writes, [(PART_START + DATA, SECTOR), (PART_START + DATA + 1, 96)]);
            // The host transport accepted a short prefix of its second
            // sector too; no payload transaction atomicity is promised.
            assert_eq!(&disk.bytes[start + SECTOR - 1..start + SECTOR + 1], b"XY");
            disk.fail_barrier = true;
        }
        if close_first {
            assert_eq!(fs.close(file), Err(E::IoError));
            assert_eq!(fs.close(file), Err(E::InvalidDescriptor));
        } else {
            assert_eq!(fs.fsync(file), Err(E::IoError));
        }
        let remaining = fs.open("file", F::READ).unwrap();
        fs.fsync(remaining).unwrap();
        fs.fsync(remaining).unwrap();
        fs.close(remaining).unwrap();
        if !close_first { fs.close(file).unwrap(); }
        {
            let disk = DISK.lock().unwrap();
            assert_eq!(disk.barriers, 2); // failed attempt, successful retry
            assert_eq!(disk.writes.len(), 2); // payload only, no slot/header writes
            let expected = header(3, 0, 10, crc32(&slot));
            for i in [PART_START, PART_START + 1] {
                assert_eq!(&disk.bytes[i * SECTOR..(i + 1) * SECTOR], &expected);
            }
        }
        // A later successful payload+metadata update consumes its obligation
        // in the normal three barriers, not an extra fourth barrier.
        let file = fs.open("file", F::READ_WRITE).unwrap();
        assert_eq!(fs.write(file, b"Z"), Ok(1));
        fs.fsync(file).unwrap();
        fs.fsync(file).unwrap();
        fs.close(file).unwrap();
        assert_eq!(DISK.lock().unwrap().barriers, 5);
    }
}

#[test]
fn aligned_short_payload_and_failed_zero_growth_keep_ordering_obligation() {
    let _kernel = crate::KERNEL.lock().unwrap();
    let mut slot = empty();
    node(&mut slot, 0, FileType::File, "file", &[(DATA, 2)]);
    for growth in [false, true] {
        init(&slot, None);
        block::register_device_with_write_barrier(DEVICE, read, write, WriteBarrier::Explicit(barrier));
        let mut fs = load().unwrap();
        let file = fs.open("file", F::READ_WRITE).unwrap();
        let start = if growth { DATA + 2 } else { DATA };
        let expected = 2 * SECTOR;
        DISK.lock().unwrap().short_lba = Some(PART_START + start);
        if growth {
            assert_eq!(fs.ftruncate_handle(file, (5 * SECTOR) as u64), Err(E::IoError));
        } else {
            assert_eq!(fs.write(file, &[0x71; SECTOR]), Err(E::IoError));
        }
        assert_eq!(fs.seek(file, 0, 1), Ok(0));
        assert_eq!(fs.stat_handle(file).unwrap().size, expected);
        fs.fsync(file).unwrap();
        fs.close(file).unwrap();
        {
            let disk = DISK.lock().unwrap();
            assert_eq!(disk.barriers, 1);
            assert_eq!(disk.writes, [(PART_START + start, 96)]);
            let expected = header(3, 0, 10, crc32(&slot));
            for i in [PART_START, PART_START + 1] {
                assert_eq!(&disk.bytes[i * SECTOR..(i + 1) * SECTOR], &expected);
            }
        }
        if growth {
            // A failed zero transfer rolls back the allocated suffix, and
            // the next actual growth owns and initializes it again.
            let file = fs.open("file", F::READ_WRITE).unwrap();
            assert_eq!(fs.ftruncate_handle(file, (5 * SECTOR) as u64),Ok(()));
            fs.seek(file,(2*SECTOR) as i64,0).unwrap();
            let mut tail=[0xff;3*SECTOR];
            assert_eq!(fs.read(file,&mut tail),Ok(tail.len()));
            assert!(tail.iter().all(|&b|b==0));
            fs.close(file).unwrap();
            assert_eq!(DISK.lock().unwrap().barriers,4);
        }
    }
}

#[test]
fn managed_domains_deny_ambient_mutation_and_limit_delegation() {
    use crate::{memfs::MemFs, sync::SpinLock, vfs::VirtualFileSystem};
    use std::sync::Arc;
    let _kernel = crate::KERNEL.lock().unwrap();
    let mut slot = empty();
    for (i, kind, path) in [
        (0, FileType::Directory, "users"), (1, FileType::Directory, "var"),
        (2, FileType::Directory, "var/managed-a"), (3, FileType::Directory, "var/managed-b"),
        (4, FileType::File, "var/managed-a/base"), (5, FileType::File, "var/outside"),
        (6, FileType::Directory, "var/managed-a2"), (7, FileType::Directory, "var/managed-a/empty"),
    ] { node(&mut slot,i,kind,path,&[]); }
    init(&slot,None);
    let mut fs = load().unwrap();
    fs.pin_installed_anchors().unwrap();
    assert_eq!(fs.configure_managed_domains(&[]),Err(E::InvalidPath));
    assert_eq!(fs.configure_managed_domains(&["var", "var/managed-a"]),Err(E::InvalidPath));
    assert_eq!(fs.configure_managed_domains(&["var/managed-a", "var/managed-a"]),Err(E::InvalidPath));
    assert_eq!(fs.configure_managed_domains(&["var/../users"]),Err(E::InvalidPath));
    assert_eq!(fs.configure_managed_domains(&["var/missing"]),Err(E::NotFound));
    assert_eq!(fs.configure_managed_domains(&["var/outside"]),Err(E::NotADirectory));
    let pre = fs.cap_open("var",F::READ_WRITE).unwrap();
    assert_eq!(fs.configure_managed_domains(&["var/managed-a"]),Err(E::PermissionDenied));
    fs.close(pre).unwrap();
    fs.configure_managed_domains(&["var/managed-a", "var/managed-b"]).unwrap();
    assert_eq!(fs.open_managed_root(2),Err(E::PermissionDenied));
    let a = fs.open_managed_root(0).unwrap();
    let b = fs.open_managed_root(1).unwrap();
    fs.seal_managed_domains();
    assert_eq!(fs.open_managed_root(0),Err(E::PermissionDenied));
    assert_eq!(fs.configure_managed_domains(&["users"]),Err(E::PermissionDenied));
    let f = fs.cap_child(a,"base",F::READ_WRITE).unwrap();
    let ro = fs.cap_child(a,"base",F::READ).unwrap();
    assert_eq!(fs.write(ro,b"deny"),Err(E::PermissionDenied));
    assert_eq!(fs.ftruncate_handle(ro,1),Err(E::PermissionDenied));
    let empty = fs.cap_child(a,"empty",F::READ_WRITE).unwrap();
    let ro_dir = fs.cap_child(a,"empty",F::READ).unwrap();
    assert_eq!(fs.cap_create_child(ro_dir,"deny",FileType::File,F::WRITE),Err(E::PermissionDenied));
    assert_eq!(fs.cap_child(ro_dir,"deny",F::WRITE),Err(E::PermissionDenied));
    assert_eq!(fs.cap_remove(a),Err(E::PermissionDenied));
    assert_eq!(fs.cap_move_to(a,b,"no"),Err(E::PermissionDenied));
    assert_eq!(fs.cap_move_to(f,b,"no"),Err(E::PermissionDenied));
    let ambient = fs.cap_open("var",F::READ_WRITE).unwrap();
    assert_eq!(fs.cap_move_to(f,ambient,"escape"),Err(E::PermissionDenied));
    let outside = fs.cap_child(ambient,"outside",F::READ_WRITE).unwrap();
    assert_eq!(fs.cap_move_to(outside,a,"import"),Err(E::PermissionDenied));
    let data = Arc::new(SpinLock::new(fs));
    let mut vfs = VirtualFileSystem::new();
    vfs.mount("/",Arc::new(SpinLock::new(MemFs::without_base_dirs()))).unwrap();
    let sys = Arc::new(SpinLock::new(MemFs::without_base_dirs()));
    vfs.publish_installed_session(sys,data.clone()).unwrap();
    let denied_open = F::from_bits(F::READ.bits()|F::CREATE.bits());
    let trunc = F::from_bits(F::READ_WRITE.bits()|F::TRUNC.bits());
    for path in ["/persist/var/managed-a/base", "/var/managed-a/base", "/var/managed-a/../managed-a/base"] {
        let read = vfs.open(path,F::READ).unwrap();
        vfs.close(read).unwrap();
        assert_eq!(vfs.open(path,F::WRITE),Err(E::PermissionDenied));
        assert_eq!(vfs.open(path,denied_open),Err(E::PermissionDenied));
        assert_eq!(vfs.open(path,trunc),Err(E::PermissionDenied));
        assert_eq!(vfs.open_capability("/",path,F::READ_WRITE).err(),Some(E::PermissionDenied));
        assert_eq!(vfs.remove_at("/",path),Err(E::PermissionDenied));
        assert_eq!(vfs.truncate_at("/",path),Err(E::PermissionDenied));
        assert_eq!(vfs.rename_at("/",path,"/var/escape"),Err(E::PermissionDenied));
    }
    assert_eq!(vfs.open("/var/managed-a/new",denied_open),Err(E::PermissionDenied));
    assert_eq!(vfs.create_at("/","/var/managed-a/new"),Err(E::PermissionDenied));
    assert_eq!(vfs.mkdir_at("/","/persist/var/managed-a/new"),Err(E::PermissionDenied));
    assert_eq!(vfs.remove_dir_at("/","/var/managed-a/empty"),Err(E::PermissionDenied));
    assert_eq!(vfs.remove_dir_at("/","/persist/var/managed-a"),Err(E::PermissionDenied));
    assert_eq!(vfs.rename_at("/","/var","/persist/other"),Err(E::PermissionDenied));
    assert_eq!(vfs.rename_at("/","/var/outside","/persist/var/managed-a/incoming"),Err(E::PermissionDenied));
    let vcap = vfs.open_capability("/","/var",F::READ_WRITE).unwrap();
    assert_eq!(vcap.child("managed-a/base",F::READ_WRITE).err(),Some(E::PermissionDenied));
    assert_eq!(vcap.create_child("managed-a",FileType::Directory,F::READ_WRITE).err(),Some(E::PermissionDenied));
    let read = vcap.child("managed-a/base",F::READ).unwrap();
    assert_eq!(read.write_at(0,b"deny"),Err(E::PermissionDenied));
    assert_eq!(read.remove(),Err(E::PermissionDenied));
    drop(read); drop(vcap);
    { let disk=DISK.lock().unwrap(); assert!(disk.writes.is_empty()); assert_eq!(disk.barriers,0); }
    {
        let mut fs = data.lock();
        assert_eq!(fs.write(f,b"owner"),Ok(5));
        fs.fsync(f).unwrap();
        let new = fs.cap_create_child(empty,"new",FileType::File,F::READ_WRITE).unwrap();
        assert_eq!(fs.write(new,b"next"),Ok(4));
        fs.fsync(new).unwrap();
        fs.cap_move_to(new,a,"selected").unwrap();
        fs.ftruncate_handle(new,5).unwrap();
        fs.ftruncate_handle(new,4).unwrap();
        fs.close(new).unwrap();
        fs.cap_remove(empty).unwrap();
        for h in [f,ro,outside,ambient,a,b] { fs.close(h).unwrap(); }
    }
    vfs.create_at("/","/var/managed-a2/ordinary").unwrap();
    drop(vfs); drop(data);
    assert!(matches!(fsck(),FsckVerdict::Clean));
    let mut fs=load().unwrap();
    fs.configure_managed_domains(&["var/managed-a","var/managed-b"]).unwrap();
    let a=fs.open_managed_root(0).unwrap(); fs.seal_managed_domains();
    let h=fs.cap_child(a,"selected",F::READ).unwrap();
    let mut bytes=[0;4]; assert_eq!(fs.read(h,&mut bytes),Ok(4)); assert_eq!(&bytes,b"next");
    assert_eq!(fs.open("var/managed-a/base",F::WRITE),Err(E::PermissionDenied));
    assert!(fs.stat("var/managed-a2/ordinary").is_ok());
}

fn directory_seed(paths:&[&str])->Vec<u8>{
    let mut slot=empty();
    for (i,path) in paths.iter().enumerate(){
        node(&mut slot,i,FileType::Directory,path,&[]);
        let offset=BITMAP*SECTOR+i*RECORD;
        let raw=&mut slot[offset..offset+RECORD];
        raw[2..4].copy_from_slice(&0o755u16.to_le_bytes());
        crc_tail(raw);
    }
    slot[BITMAP*SECTOR..].to_vec()
}
#[test]
fn seeded_installer_v3_is_prepared_without_writes_and_durably_verified(){
    let _kernel=crate::KERNEL.lock().unwrap();
    init(&empty(),None);
    block::register_device_with_write_barrier(DEVICE,read,write,WriteBarrier::Explicit(barrier));
    let seed=directory_seed(&["users","var","var/managed","var/inbox"]);
    let mut prepared=dunitfs::PreparedSeededV3::prepare_fixture(DEVICE,PART_START as u64,SECTORS as u64,&seed).unwrap();
    assert!(DISK.lock().unwrap().writes.is_empty());
    prepared.write_and_verify().unwrap();
    assert_eq!(DISK.lock().unwrap().barriers,3);
    let mut fs=load().unwrap();
    for path in ["users","var","var/managed","var/inbox"] {
        assert_eq!(fs.stat(path).unwrap().file_type,FileType::Directory);
    }
    drop(fs);
    assert!(fsck()==FsckVerdict::Clean);
    let disk=DISK.lock().unwrap();
    let a=PART_START*SECTOR;
    assert_eq!(&disk.bytes[a..a+SECTOR],&disk.bytes[a+SECTOR..a+2*SECTOR]);
    let spare=(PART_START+2+SLOT_SECTORS)*SECTOR;
    assert!(disk.bytes[spare..spare+SLOT_SECTORS*SECTOR].iter().all(|&b|b==0));
    assert!(disk.writes.iter().all(|&(lba,count)| lba>=PART_START && lba+count.div_ceil(SECTOR)<=PART_START+SECTORS));
}
#[test]
fn seeded_installer_rejects_noncanonical_or_unsupported_seeds_without_writes(){
    let _kernel=crate::KERNEL.lock().unwrap();
    init(&empty(),None);
    let paths=&["users","var","var/managed"];
    let valid=directory_seed(paths);
    let mut bad=valid.clone(); bad[RECORD*5+12]=1; // inactive record must be zero
    let mut bad_crc=valid.clone();bad_crc[10]^=1;
    let missing=directory_seed(&["users","var/managed"]);
    let duplicate=directory_seed(&["users","var","var"]);
    for seed in [&bad[..],&bad_crc[..],&missing[..],&duplicate[..],&valid[..valid.len()-1]]{
        assert!(dunitfs::PreparedSeededV3::prepare_fixture(DEVICE,PART_START as u64,SECTORS as u64,seed).is_err());
    }
    block::register_device_with_write_barrier(DEVICE,read,write,WriteBarrier::Unknown);
    assert_eq!(dunitfs::PreparedSeededV3::prepare_fixture(DEVICE,PART_START as u64,SECTORS as u64,&valid).err(),Some(DunitFsError::UnsupportedOrdering));
    assert!(DISK.lock().unwrap().writes.is_empty());
}
#[test]
fn seeded_installer_barrier_fault_never_reports_success(){
    let _kernel=crate::KERNEL.lock().unwrap();
    init(&empty(),None);
    block::register_device_with_write_barrier(DEVICE,read,write,WriteBarrier::Explicit(barrier));
    let seed=directory_seed(&["users","var"]);
    let mut prepared=dunitfs::PreparedSeededV3::prepare_fixture(DEVICE,PART_START as u64,SECTORS as u64,&seed).unwrap();
    DISK.lock().unwrap().fail_barrier=true;
    assert_eq!(prepared.write_and_verify(),Err(DunitFsError::Io));
    let disk=DISK.lock().unwrap();
    assert_eq!(disk.barriers,1);
    let a=PART_START*SECTOR;
    assert!(disk.bytes[a..a+2*SECTOR].iter().all(|&b|b==0));
}

// A real DunitFS metadata/allocator exercise on a sparse 16GiB device. The
// backing model retains metadata and exactly two final payload sectors; any
// unexpected transfer to the synthetic filler extent is rejected.
const BIG_BLOCKS:usize=16*1024*1024*1024/SECTOR;
const BIG_BITMAP:usize=BIG_BLOCKS.div_ceil(SECTOR*8);
const BIG_SLOT:usize=BIG_BITMAP+V3_NODES*RECORD/SECTOR;
const BIG_DATA:usize=2+2*BIG_SLOT;
const BIG_DEVICE:BlockDeviceInfo=BlockDeviceInfo{
    name:"dunitfs-v3-large-fixture",driver:"memory",block_size:SECTOR,
    blocks:(PART_START+BIG_BLOCKS) as u64,readonly:false,
};
struct BigDisk { meta:Vec<u8>, tail:[u8;2*SECTOR], tail_writes:usize, barriers:usize }
static BIG_DISK:Mutex<BigDisk>=Mutex::new(BigDisk{meta:Vec::new(),tail:[0;2*SECTOR],tail_writes:0,barriers:0});
fn big_range(lba:u64,len:usize)->Result<(bool,usize),BlockError>{
    let lba=usize::try_from(lba).map_err(|_|BlockError::Io)?;
    let relative=lba.checked_sub(PART_START).ok_or(BlockError::Io)?;
    let end=relative.checked_add(len.div_ceil(SECTOR)).ok_or(BlockError::Io)?;
    if len%SECTOR!=0{return Err(BlockError::Io)}
    if end<=BIG_DATA{Ok((false,relative*SECTOR))}
    else if relative>=BIG_BLOCKS-2&&end<=BIG_BLOCKS{Ok((true,(relative-(BIG_BLOCKS-2))*SECTOR))}
    else{Err(BlockError::Io)}
}
fn big_read(lba:u64,buf:&mut[u8])->Result<usize,BlockError>{
    let(tail,at)=big_range(lba,buf.len())?;
    let disk=BIG_DISK.lock().unwrap();
    let src=if tail{&disk.tail[..]}else{&disk.meta[..]};
    buf.copy_from_slice(&src[at..at+buf.len()]);Ok(buf.len())
}
fn big_write(lba:u64,buf:&[u8])->Result<usize,BlockError>{
    let(tail,at)=big_range(lba,buf.len())?;
    let mut disk=BIG_DISK.lock().unwrap();
    if tail{disk.tail[at..at+buf.len()].copy_from_slice(buf);disk.tail_writes+=1;}
    else{disk.meta[at..at+buf.len()].copy_from_slice(buf);}
    Ok(buf.len())
}
fn big_barrier()->Result<(),BlockError>{BIG_DISK.lock().unwrap().barriers+=1;Ok(())}
#[test]
fn v3_max_capacity_allocates_last_sectors_reopens_and_refuses_enospc(){
    let _kernel=crate::KERNEL.lock().unwrap();
    let mut slot=vec![0;BIG_SLOT*SECTOR];
    slot[..BIG_BITMAP*SECTOR].fill(0xff);
    // Two free final blocks, all earlier ones accounted for by metadata and one file.
    slot[BIG_BITMAP*SECTOR-1]=0x3f;
    let filler=&mut slot[BIG_BITMAP*SECTOR..BIG_BITMAP*SECTOR+RECORD];
    filler[0]=1;filler[1]=1;filler[2..4].copy_from_slice(&0o644u16.to_le_bytes());filler[4]=1;
    let count=(BIG_BLOCKS-2-BIG_DATA) as u64;
    filler[8..16].copy_from_slice(&(count*SECTOR as u64).to_le_bytes());
    filler[32..40].copy_from_slice(&(BIG_DATA as u64).to_le_bytes());
    filler[40..48].copy_from_slice(&count.to_le_bytes());
    filler[128..130].copy_from_slice(&6u16.to_le_bytes());filler[132..138].copy_from_slice(b"filler");
    crc_tail(filler);
    let mut head=header(3,0,1,crc32(&slot));
    for (offset,value) in [(16,BIG_BLOCKS as u64),(64,2),(72,(2+BIG_SLOT) as u64),(80,BIG_DATA as u64)]{
        head[offset..offset+8].copy_from_slice(&value.to_le_bytes());
    }
    for (offset,value) in [(44,BIG_BITMAP as u32),(48,BIG_SLOT as u32)]{
        head[offset..offset+4].copy_from_slice(&value.to_le_bytes());
    }
    crc_tail(&mut head);
    {
        let mut disk=BIG_DISK.lock().unwrap();disk.meta=vec![0;BIG_DATA*SECTOR];
        disk.meta[..SECTOR].copy_from_slice(&head);disk.meta[SECTOR..2*SECTOR].copy_from_slice(&head);
        disk.meta[2*SECTOR..2*SECTOR+slot.len()].copy_from_slice(&slot);
        disk.tail.fill(0);disk.tail_writes=0;disk.barriers=0;
    }
    drop(slot);
    block::register_device_with_write_barrier(BIG_DEVICE,big_read,big_write,WriteBarrier::Explicit(big_barrier));
    let load=||DunitFs::load_installed_data(BIG_DEVICE,PART_START as u64,BIG_BLOCKS as u64);
    let mut fs=load().unwrap();
    fs.create("last").unwrap();
    let h=fs.open("last",F::READ_WRITE).unwrap();
    let payload=[0x5a;2*SECTOR];
    assert_eq!(fs.write(h,&payload),Ok(payload.len()));
    fs.fsync(h).unwrap();
    assert_eq!(fs.write(h,b"x"),Err(E::NoSpace));
    assert_eq!(fs.stat_handle(h).unwrap().size,payload.len());
    fs.close(h).unwrap();drop(fs);
    {
        let disk=BIG_DISK.lock().unwrap();
        assert_eq!(disk.tail,payload);
        assert!(disk.tail_writes>0&&disk.barriers>0);
    }
    let mut fs=load().unwrap();let h=fs.open("last",F::READ).unwrap();
    let mut got=[0;2*SECTOR];assert_eq!(fs.read(h,&mut got),Ok(got.len()));assert_eq!(got,payload);
    fs.close(h).unwrap();drop(fs);
    assert!(dunitfs::fsck(BIG_DEVICE,PART_START as u64,BIG_BLOCKS as u64).unwrap().verdict==FsckVerdict::Clean);
}
