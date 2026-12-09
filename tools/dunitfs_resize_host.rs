//! Exercise the native VFS path with recorded and short block transfers.
use crate::drivers::block::{self, BlockDeviceInfo, BlockError, BLOCK_DMA_BUFFER_BYTES};
use crate::dunitfs::{self, FsckVerdict};
use crate::vfs::{self, OpenFile, OpenFlags, VfsError};
use std::sync::{Arc, Mutex};

const BLOCK: usize = 512;
const PART_START: u64 = 8;
const PART_BLOCKS: u64 = 512;
const DEVICE: BlockDeviceInfo = BlockDeviceInfo {
    name: "resize-test",
    driver: "memory",
    block_size: BLOCK,
    blocks: PART_START + PART_BLOCKS,
    readonly: false,
};

struct Disk {
    bytes: Vec<u8>,
    reads: Vec<u64>,
    writes: Vec<u64>,
    short_at: Option<u64>,
}

static DISK: Mutex<Disk> = Mutex::new(Disk {
    bytes: Vec::new(),
    reads: Vec::new(),
    writes: Vec::new(),
    short_at: None,
});

fn read(lba: u64, buf: &mut [u8]) -> Result<usize, BlockError> {
    let mut disk = DISK.lock().unwrap();
    let start = lba as usize * BLOCK;
    buf.copy_from_slice(&disk.bytes[start..start + buf.len()]);
    disk.reads.push(lba);
    Ok(buf.len())
}

fn write(lba: u64, buf: &[u8]) -> Result<usize, BlockError> {
    let mut disk = DISK.lock().unwrap();
    let len = if disk.short_at == Some(lba) {
        disk.short_at = None;
        assert!(buf.len() > BLOCK);
        BLOCK
    } else {
        buf.len()
    };
    let start = lba as usize * BLOCK;
    disk.bytes[start..start + len].copy_from_slice(&buf[..len]);
    disk.writes.push(lba);
    Ok(len)
}

fn open(path: &str) -> (vfs::FileDescriptor, Arc<OpenFile>) {
    let flags = OpenFlags::from_bits(OpenFlags::READ_WRITE.bits() | OpenFlags::CREATE.bits());
    let fd = vfs::open_path("/", path, flags).unwrap();
    (fd, vfs::pin_file(fd).unwrap())
}

fn take_io() -> (Vec<u64>, Vec<u64>) {
    let mut disk = DISK.lock().unwrap();
    (
        std::mem::take(&mut disk.reads),
        std::mem::take(&mut disk.writes),
    )
}

fn assert_suffix_reusable(lba: u64) {
    let path = "/persist/probe";
    let (fd, probe) = open(path);
    take_io();
    assert_eq!(probe.write(&[0xbd; BLOCK]), Ok(BLOCK));
    assert_eq!(take_io(), (vec![], vec![lba]));
    drop(probe);
    vfs::close_fd(fd).unwrap();
    vfs::on_path(path, |fs, path| fs.remove(path)).unwrap();
}

#[test]
fn fragmented_resize_reuses_suffix_and_rolls_back_failed_growth() {
    let _up = crate::KERNEL.lock().unwrap();
    DISK.lock().unwrap().bytes = vec![0; DEVICE.blocks as usize * BLOCK];
    vfs::init().unwrap();
    block::register_device(DEVICE, read, write);
    dunitfs::format(DEVICE, PART_START, PART_BLOCKS).unwrap();
    dunitfs::mount_global(
        &mut vfs::get_vfs().unwrap(),
        "/persist",
        DEVICE,
        PART_START,
        PART_BLOCKS,
    )
    .unwrap();

    let (fd, file) = open("/persist/fragmented");
    let (blocker_fd, blocker) = open("/persist/blocker");
    take_io();
    assert_eq!(file.write(&[0x11; BLOCK * 2]), Ok(BLOCK * 2));
    assert_eq!(blocker.write(&[0x22; BLOCK]), Ok(BLOCK));
    assert_eq!(file.write(&[0x33; BLOCK * 3]), Ok(BLOCK * 3));
    let (_, writes) = take_io();
    let first = writes[0];
    assert_eq!(writes, [first, first + 2, first + 3]);
    file.fsync().unwrap();

    let prefix = BLOCK * 3 + 13;
    take_io();
    assert_eq!(file.ftruncate(prefix as u64), Ok(()));
    let (reads, writes) = take_io();
    assert!(reads.is_empty());
    assert!(!writes.is_empty() && writes.iter().all(|&lba| lba < first));
    assert_eq!(file.seek(0, 1), Ok((BLOCK * 5) as u64));

    let all_data = (PART_START + PART_BLOCKS - first) * BLOCK as u64;
    // The blocker prevents one file from owning the entire data region.
    assert_eq!(file.ftruncate(all_data), Err(VfsError::IoError));
    assert_eq!(file.stat().unwrap().size, prefix);
    assert_eq!(take_io(), (vec![], vec![]));
    let released = first + 5;
    assert_suffix_reusable(released);

    let eof_sector = released - 1;
    let second_batch = eof_sector + (BLOCK_DMA_BUFFER_BYTES / BLOCK) as u64;
    DISK.lock().unwrap().short_at = Some(second_batch);
    take_io();
    assert_eq!(file.ftruncate((BLOCK * 300) as u64), Err(VfsError::IoError));
    assert_eq!(file.stat().unwrap().size, prefix);
    assert_eq!(
        take_io(),
        (vec![eof_sector], vec![eof_sector, second_batch])
    );
    assert_suffix_reusable(released);

    let mut expected = vec![0x11; BLOCK * 2];
    expected.resize(prefix, 0x33);
    let grown_size = prefix + BLOCK_DMA_BUFFER_BYTES + 13;
    take_io();
    assert_eq!(file.ftruncate(grown_size as u64), Ok(()));
    let (reads, writes) = take_io();
    assert_eq!(reads, [eof_sector]);
    let data_writes: Vec<_> = writes.into_iter().filter(|&lba| lba >= first).collect();
    assert_eq!(data_writes, [eof_sector, second_batch]);
    let mut grown_bytes = vec![0xa5; grown_size + 1];
    assert_eq!(file.read_at(0, &mut grown_bytes), Ok(grown_size));
    assert_eq!(&grown_bytes[..prefix], expected.as_slice());
    assert!(grown_bytes[prefix..grown_size].iter().all(|&byte| byte == 0));
    assert_eq!(grown_bytes[grown_size], 0xa5);
    assert_eq!(file.ftruncate(prefix as u64), Ok(()));

    let mut bytes = vec![0; BLOCK * 10];
    assert_eq!(file.read_at(0, &mut bytes), Ok(prefix));
    assert_eq!(&bytes[..prefix], expected.as_slice());
    let gap_end = BLOCK * 8 + 7;
    file.seek(gap_end as i64, 0).unwrap();
    assert_eq!(file.write(b"ok"), Ok(2));
    expected.resize(gap_end, 0);
    expected.extend_from_slice(b"ok");
    assert_eq!(file.read_at(0, &mut bytes), Ok(expected.len()));
    assert_eq!(&bytes[..expected.len()], expected.as_slice());

    let old_key = file.mapping_info().unwrap().1.unwrap();
    // Populate read-ahead before a short overwrite which changes one sector.
    assert_eq!(file.read_at(0, &mut bytes[..1]), Ok(1));
    DISK.lock().unwrap().short_at = Some(first);
    file.seek(0, 0).unwrap();
    assert_eq!(file.write(&[0xa5; BLOCK * 2]), Err(VfsError::IoError));
    assert_eq!(file.seek(0, 1), Ok(0));
    assert_ne!(file.mapping_info().unwrap().1.unwrap(), old_key);
    expected[..BLOCK].fill(0xa5);
    assert_eq!(file.read_at(0, &mut bytes), Ok(expected.len()));
    assert_eq!(&bytes[..expected.len()], expected.as_slice());
    assert_eq!(blocker.read_at(0, &mut bytes), Ok(BLOCK));
    assert_eq!(&bytes[..BLOCK], &[0x22; BLOCK]);

    file.fsync().unwrap();
    for (fd, file) in [(fd, file), (blocker_fd, blocker)] {
        drop(file);
        vfs::close_fd(fd).unwrap();
    }
    assert_eq!(vfs::get_vfs().unwrap().open_file_count(), 0);
    assert!(matches!(
        dunitfs::fsck(DEVICE, PART_START, PART_BLOCKS).verdict,
        FsckVerdict::Clean
    ));
}
