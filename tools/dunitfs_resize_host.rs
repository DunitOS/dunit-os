//! Exercise the native VFS path with recorded and short block transfers.
use crate::drivers::block::{self, BlockDeviceInfo, BlockError, BLOCK_DMA_BUFFER_BYTES};
use crate::dunitfs::{self, FsckVerdict};
use crate::vfs::{self, OpenFile, OpenFlags, VfsError};
use std::sync::{Arc, Mutex, Once};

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
    short_write: Option<ShortWrite>,
}

#[derive(Clone, Copy)]
struct ShortWrite {
    lba: u64,
    bytes: usize,
    error: Option<BlockError>,
}

static DISK: Mutex<Disk> = Mutex::new(Disk {
    bytes: Vec::new(),
    reads: Vec::new(),
    writes: Vec::new(),
    short_write: None,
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
    let (len, error) = match disk.short_write {
        Some(fault) if fault.lba == lba => {
            disk.short_write = None;
            assert!(fault.bytes < buf.len());
            (fault.bytes, fault.error)
        }
        _ => (buf.len(), None),
    };
    let start = lba as usize * BLOCK;
    disk.bytes[start..start + len].copy_from_slice(&buf[..len]);
    disk.writes.push(lba);
    error.map_or(Ok(len), Err)
}

fn inject_short_write(lba: u64, bytes: usize, error: Option<BlockError>) {
    DISK.lock().unwrap().short_write = Some(ShortWrite { lba, bytes, error });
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

fn remove(path: &str) {
    vfs::on_path(path, |fs, path| fs.remove(path)).unwrap();
}

fn assert_suffix_reusable(lba: u64) {
    let path = "/persist/probe";
    let (fd, probe) = open(path);
    take_io();
    assert_eq!(probe.write(&[0xbd; BLOCK]), Ok(BLOCK));
    assert_eq!(take_io(), (vec![], vec![lba]));
    drop(probe);
    vfs::close_fd(fd).unwrap();
    remove(path);
}

fn mount_disk() {
    static MOUNT: Once = Once::new();
    MOUNT.call_once(|| {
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
    });
}

#[test]
fn fragmented_resize_reuses_suffix_and_rolls_back_failed_growth() {
    let _up = crate::KERNEL.lock().unwrap();
    mount_disk();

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
    inject_short_write(second_batch, BLOCK, None);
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
    assert!(grown_bytes[prefix..grown_size]
        .iter()
        .all(|&byte| byte == 0));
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
    inject_short_write(first, BLOCK, None);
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
        dunitfs::fsck(DEVICE, PART_START, PART_BLOCKS)
            .unwrap()
            .verdict,
        FsckVerdict::Clean
    ));
    remove("/persist/fragmented");
    remove("/persist/blocker");
}

#[test]
fn full_extent_table_grows_into_free_tail_after_short_write() {
    let _up = crate::KERNEL.lock().unwrap();
    mount_disk();

    const EXTENTS: usize = 6;
    let path = "/persist/extent-limit";
    let blockers: Vec<_> = (0..EXTENTS - 1)
        .map(|index| format!("/persist/blocker-{index}"))
        .collect();
    let (fd, file) = open(path);
    let mut prefix = [0; EXTENTS * BLOCK];
    let mut allocations = Vec::new();
    for (index, sector) in prefix.chunks_exact_mut(BLOCK).enumerate() {
        sector.fill(0x51 + index as u8);
        take_io();
        assert_eq!(file.write(sector), Ok(BLOCK));
        allocations.extend(take_io().1);
        if let Some(path) = blockers.get(index) {
            let (fd, blocker) = open(path);
            take_io();
            assert_eq!(blocker.write(&[0x61; BLOCK]), Ok(BLOCK));
            allocations.extend(take_io().1);
            drop(blocker);
            vfs::close_fd(fd).unwrap();
        }
    }
    let first = allocations[0];
    let tail = first + (EXTENTS * 2 - 1) as u64;
    assert!(allocations.into_iter().eq(first..tail));
    let hole = first + 1;
    remove(&blockers[0]);

    let grown_size = prefix.len() + BLOCK * 2;
    inject_short_write(tail, BLOCK, None);
    take_io();
    assert_eq!(file.ftruncate(grown_size as u64), Err(VfsError::IoError));
    assert_eq!(
        take_io(),
        (vec![], vec![tail]),
        "growth must reach the free tail"
    );
    assert_eq!(file.stat().unwrap().size, prefix.len());
    let mut data = vec![0xa5; grown_size + 1];
    assert_eq!(file.read_at(0, &mut data), Ok(prefix.len()));
    assert_eq!(&data[..prefix.len()], &prefix);
    assert_eq!(data[prefix.len()], 0xa5);

    // Reserve the earlier hole before probing the rolled-back tail.
    let probes = [
        ("/persist/hole-probe", hole, BLOCK),
        ("/persist/tail-probe", tail, BLOCK * 2),
    ];
    for (path, lba, size) in probes {
        let (fd, probe) = open(path);
        take_io();
        assert_eq!(probe.write(&vec![0xbd; size]), Ok(size));
        assert_eq!(take_io(), (vec![], vec![lba]));
        drop(probe);
        vfs::close_fd(fd).unwrap();
    }
    for (path, _, _) in probes {
        remove(path);
    }

    take_io();
    assert_eq!(file.ftruncate(grown_size as u64), Ok(()));
    let (reads, writes) = take_io();
    assert!(reads.is_empty());
    assert!(writes.into_iter().filter(|&lba| lba >= first).eq([tail]));
    assert_eq!(file.read_at(0, &mut data), Ok(grown_size));
    assert_eq!(&data[..prefix.len()], &prefix);
    assert_eq!(&data[prefix.len()..grown_size], &[0; BLOCK * 2]);
    assert_eq!(data[grown_size], 0xa5);

    drop(file);
    vfs::close_fd(fd).unwrap();
    assert_eq!(vfs::get_vfs().unwrap().open_file_count(), 0);
    let report = dunitfs::fsck(DEVICE, PART_START, PART_BLOCKS).unwrap();
    assert!(matches!(report.verdict, FsckVerdict::Clean));
    assert_eq!(report.bitmap_errors, 0);
    remove(path);
    for path in &blockers[1..] {
        remove(path);
    }
}

const PRIMARY: u64 = PART_START;
const BACKUP: u64 = PART_START + 1;
const TORN_BYTES: usize = BLOCK / 4;

fn disk_bytes(lba: u64, len: usize) -> Vec<u8> {
    let offset = lba as usize * BLOCK;
    DISK.lock().unwrap().bytes[offset..offset + len].to_vec()
}

fn slot_bytes(header: &[u8]) -> usize {
    u32::from_le_bytes(header[48..52].try_into().unwrap()) as usize * BLOCK
}

fn clean_generation(primary_ok: bool, backup_ok: bool) -> u64 {
    let report = dunitfs::fsck(DEVICE, PART_START, PART_BLOCKS).unwrap();
    assert!(matches!(report.verdict, FsckVerdict::Clean));
    assert!(report.slot_crc_ok);
    assert_eq!(
        (report.primary_ok, report.backup_ok),
        (primary_ok, backup_ok)
    );
    report.generation
}

#[test]
fn retry_preserves_the_primary_after_a_torn_backup() {
    let _up = crate::KERNEL.lock().unwrap();
    mount_disk();

    let path = "/persist/mirror-retry";
    take_io();
    let (fd, file) = open(path);
    let writes = take_io().1;
    assert_eq!(&writes[1..], &[PRIMARY, BACKUP]);
    let original_slot = writes[0];
    let original_generation = clean_generation(true, true);
    let original_backup = disk_bytes(BACKUP, BLOCK);

    assert_eq!(file.write(&[0xa1; BLOCK]), Ok(BLOCK));
    take_io();
    inject_short_write(BACKUP, TORN_BYTES, Some(BlockError::Io));
    assert_eq!(file.fsync(), Err(VfsError::IoError));
    let writes = take_io().1;
    assert_eq!(&writes[1..], &[PRIMARY, BACKUP]);
    let published_slot = writes[0];
    assert_ne!(published_slot, original_slot);
    let header = disk_bytes(PRIMARY, BLOCK);
    let slot = disk_bytes(published_slot, slot_bytes(&header));
    let torn_backup = disk_bytes(BACKUP, BLOCK);
    assert_ne!(torn_backup, original_backup);
    assert_eq!(torn_backup[..TORN_BYTES], header[..TORN_BYTES]);
    assert_eq!(torn_backup[TORN_BYTES..], original_backup[TORN_BYTES..]);
    assert_eq!(clean_generation(true, false), original_generation + 1);

    // Grow the file so rewriting the confirmed slot would change its CRC.
    assert_eq!(file.write(&[0xb2; BLOCK]), Ok(BLOCK));
    take_io();
    inject_short_write(BACKUP, TORN_BYTES, None);
    assert_eq!(file.fsync(), Err(VfsError::IoError));
    assert_eq!(disk_bytes(PRIMARY, BLOCK), header);
    assert_eq!(disk_bytes(published_slot, slot.len()), slot);
    assert_ne!(disk_bytes(BACKUP, BLOCK), torn_backup);
    assert_eq!(take_io().1, [original_slot, BACKUP]);
    assert_eq!(clean_generation(true, false), original_generation + 1);

    take_io();
    file.fsync().unwrap();
    assert_eq!(take_io().1, [original_slot, BACKUP, PRIMARY]);
    assert_eq!(disk_bytes(PRIMARY, BLOCK), disk_bytes(BACKUP, BLOCK));
    assert_eq!(clean_generation(true, true), original_generation + 2);
    let mut data = [0; BLOCK * 2];
    assert_eq!(file.read_at(0, &mut data), Ok(data.len()));
    assert_eq!(&data[..BLOCK], &[0xa1; BLOCK]);
    assert_eq!(&data[BLOCK..], &[0xb2; BLOCK]);

    drop(file);
    vfs::close_fd(fd).unwrap();
    remove(path);
}

#[test]
fn short_first_superblock_write_preserves_the_backup() {
    let _up = crate::KERNEL.lock().unwrap();
    mount_disk();

    let path = "/persist/primary-retry";
    take_io();
    let (fd, file) = open(path);
    let writes = take_io().1;
    assert_eq!(&writes[1..], &[PRIMARY, BACKUP]);
    let published_slot = writes[0];
    let generation = clean_generation(true, true);
    let header = disk_bytes(BACKUP, BLOCK);
    let slot = disk_bytes(published_slot, slot_bytes(&header));

    assert_eq!(file.write(&[0xc3; BLOCK]), Ok(BLOCK));
    take_io();
    inject_short_write(PRIMARY, TORN_BYTES, None);
    assert_eq!(file.fsync(), Err(VfsError::IoError));
    let writes = take_io().1;
    assert_eq!(&writes[1..], &[PRIMARY]);
    let pending_slot = writes[0];
    assert_ne!(pending_slot, published_slot);
    assert_eq!(disk_bytes(BACKUP, BLOCK), header);
    assert_eq!(disk_bytes(published_slot, slot.len()), slot);
    assert_eq!(clean_generation(false, true), generation);

    take_io();
    file.fsync().unwrap();
    assert_eq!(take_io().1, [pending_slot, PRIMARY, BACKUP]);
    assert_eq!(disk_bytes(PRIMARY, BLOCK), disk_bytes(BACKUP, BLOCK));
    assert_eq!(clean_generation(true, true), generation + 1);

    drop(file);
    vfs::close_fd(fd).unwrap();
    remove(path);
}

#[test]
fn shared_native_read_preserves_open_description_cursor_and_checked_sink() {
    use crate::native_call::numbers::{EBADF,EFAULT,EINVAL};
    use crate::native_read::{read_open_file,ReadRequest,MAX_USER_COPY};
    let _up = crate::KERNEL.lock().unwrap();
    mount_disk();
    let path="/persist/native-read-service";
    let (fd, file)=open(path);
    let payload:Vec<u8>=(1..=64).collect();
    assert_eq!(file.write(&payload),Ok(payload.len()));
    file.seek(0,0).unwrap();
    let mut dst=[0xa5;64];
    let request=|count|ReadRequest::validate(0x20_1000,count,|a,n|{assert_eq!(a,0x20_1000);assert_eq!(n,count);Ok(())}).unwrap();
    assert_eq!(read_open_file(request(8),||vfs::pin_file(fd),|a,b|{
        assert_eq!(a,0x20_1000);dst[..b.len()].copy_from_slice(b);Ok(())
    }),8);
    assert_eq!(&dst[..8],&payload[..8]);assert!(dst[8..].iter().all(|&b|b==0xa5));
    assert_eq!(file.seek(0,1),Ok(8));
    // A numeric rejected request has no file owner lookup or cursor effect.
    assert_eq!(ReadRequest::validate(0,1,|_,_|Err(EFAULT)).err(),Some(EFAULT));
    assert_eq!(ReadRequest::validate(0,MAX_USER_COPY+1,|_,_|panic!("oversize entered validator")).err(),Some(EINVAL));
    assert_eq!(file.seek(0,1),Ok(8));
    assert_eq!(read_open_file(request(0),||panic!("zero read pinned file"),|_,_|panic!("zero read copied")),0);
    // Permission failure in an authenticated mapped sink is returned. The
    // existing shared file cursor intentionally advances on a completed
    // backend read; this helper does not rewind across concurrent consumers.
    assert_eq!(read_open_file(request(16),||vfs::pin_file(fd),|_,b|{
        assert_eq!(b,&payload[8..24]);Err(EFAULT)
    }),EFAULT);
    assert_eq!(file.seek(0,1),Ok(24));
    // A legitimate pin outlives removal of the numeric namespace descriptor.
    vfs::close_fd(fd).unwrap();
    assert!(matches!(vfs::pin_file(fd),Err(VfsError::InvalidDescriptor)));
    assert_eq!(read_open_file(request(1),||vfs::pin_file(fd),|_,_|panic!("stale fd copied")),EBADF);
    dst.fill(0xa5);
    assert_eq!(read_open_file(request(64),||Ok(file.clone()),|_,b|{
        dst[..b.len()].copy_from_slice(b);Ok(())
    }),40);
    assert_eq!(&dst[..40],&payload[24..]);
    assert!(dst[40..].iter().all(|&b|b==0xa5));
    assert_eq!(read_open_file(request(1),||Ok(file.clone()),|_,_|panic!("EOF copied")),0);
    assert_eq!(file.seek(0,1),Ok(64));
    drop(file);
    remove(path);
    assert_eq!(vfs::get_vfs().unwrap().open_file_count(),0);
}

#[test]
fn shared_native_write_preserves_actual_open_file_rights_append_and_complete_input() {
    use crate::native_call::numbers::{EACCES,EFAULT,EINVAL,EIO};
    use crate::native_read::MAX_USER_COPY;
    use crate::native_write::{write_owned,WriteRequest};
    let _up = crate::KERNEL.lock().unwrap();
    mount_disk();
    let path="/persist/native-write-service";
    let (fd, file)=open(path);
    let from = |bytes:&[u8]| WriteRequest::from_user(0x20_1001,bytes.len(),|address,count|{
        assert_eq!(address,0x20_1001);assert_eq!(count,bytes.len());Ok(bytes.to_vec())
    }).unwrap();
    assert_eq!(write_owned(&from(b"abc"),|bytes|vfs::pin_file(fd)?.write(bytes)),3);
    assert_eq!(file.seek(0,1),Ok(3));

    // Invalid/partial input never produces a request or advances the file.
    assert_eq!(WriteRequest::from_user(0,1,|_,_|Err(EFAULT)).err(),Some(EFAULT));
    assert_eq!(WriteRequest::from_user(0,MAX_USER_COPY+1,|_,_|panic!("oversized copy")).err(),Some(EINVAL));
    assert_eq!(WriteRequest::from_user(0x20_1000,4,|_,_|Ok(vec![1,2])).err(),Some(EFAULT));
    let zero=WriteRequest::from_user(0,0,|_,_|panic!("zero copy")).unwrap();
    assert_eq!(write_owned(&zero,|_|panic!("zero write")),0);
    assert_eq!(file.seek(0,1),Ok(3));

    let read_fd=vfs::open_path("/",path,OpenFlags::READ).unwrap();
    let read=vfs::pin_file(read_fd).unwrap();
    assert_eq!(write_owned(&from(b"x"),|bytes|read.write(bytes)),EACCES);
    assert_eq!(read.seek(0,1),Ok(0));
    // Actual OpenFile::write retains its append positioning and invalidation
    // policy; seek the append description backwards before using the helper.
    let flags=OpenFlags::from_bits(OpenFlags::WRITE.bits()|OpenFlags::APPEND.bits());
    let append_fd=vfs::open_path("/",path,flags).unwrap();
    let append=vfs::pin_file(append_fd).unwrap();
    assert_eq!(append.seek(0,0),Ok(0));
    assert_eq!(write_owned(&from(b"def"),|bytes|append.write(bytes)),3);
    assert_eq!(append.seek(0,1),Ok(6));
    let mut actual=[0;6];
    assert_eq!(read.read(&mut actual),Ok(6));assert_eq!(&actual,b"abcdef");
    // Shared helper must not invent full-length success on short backend write.
    assert_eq!(write_owned(&from(b"1234"),|_|Ok(2)),2);
    assert_eq!(write_owned(&from(b"12"),|_|Ok(3)),EIO);
    drop(append);drop(read);drop(file);
    for fd in [append_fd,read_fd,fd] {vfs::close_fd(fd).unwrap();}
    remove(path);
    assert_eq!(vfs::get_vfs().unwrap().open_file_count(),0);
}

#[test]
fn shared_native_seek_stat_keeps_real_description_and_wire_contract() {
    use crate::native_call::numbers::{EBADF,EFAULT,EINVAL};
    use crate::native_file_meta::{file_stat_bytes,seek_open_file,StatRequest};
    use crate::fs::vfs::{FileType,FileStat};
    let _up = crate::KERNEL.lock().unwrap();
    mount_disk();
    let path = "/persist/native-file-meta";
    let (fd, file) = open(path);
    assert_eq!(file.write(b"0123456789"), Ok(10));
    let seek = |offset, whence| seek_open_file(offset, whence, || vfs::pin_file(fd));
    assert_eq!(seek(3,0), 3);
    assert_eq!(seek(2,1), 5);
    assert_eq!(seek(-1,2), 9);
    assert_eq!(seek(-10,1), EINVAL);
    assert_eq!(seek(i64::MAX,1), EINVAL);
    assert_eq!(seek(0,3), EINVAL);
    assert_eq!(file.seek(0,1), Ok(9));
    let request = StatRequest::validate(0x20_1001, |a,n| {
        assert_eq!((a,n), (0x20_1001,16));
        Ok(())
    }).unwrap();
    let mut bytes = [0xa5; 17];
    assert_eq!(request.report(|| vfs::pin_file(fd)?.stat(), |a,b| {
        assert_eq!(a,0x20_1001);
        bytes[..b.len()].copy_from_slice(b);
        Ok(())
    }), 0);
    assert_eq!(&bytes[..16], &[1,0,0,0,0,0,0,0,10,0,0,0,0,0,0,0]);
    assert_eq!(bytes[16], 0xa5);
    assert_eq!(file.seek(0,1), Ok(9));
    assert_eq!(request.report(|| vfs::pin_file(fd)?.stat(), |_,_| Err(EFAULT)), EFAULT);
    assert_eq!(file.seek(0,1), Ok(9));
    assert!(matches!(StatRequest::validate(0, |_,_| Err(EFAULT)), Err(EFAULT)));
    for (kind, tag) in [(FileType::File,1),(FileType::Directory,2),(FileType::Device,3)] {
        let wire = file_stat_bytes(FileStat {file_type:kind,size:0x1122334455667788});
        assert_eq!(&wire[..8], &[tag,0,0,0,0,0,0,0]);
        assert_eq!(&wire[8..], &[0x88,0x77,0x66,0x55,0x44,0x33,0x22,0x11]);
    }
    vfs::close_fd(fd).unwrap();
    assert_eq!(seek(0,0), EBADF);
    assert_eq!(request.report(|| vfs::pin_file(fd)?.stat(), |_,_| panic!("stale fd copied")), EBADF);
    // Real pinned description remains valid after its namespace reference closes.
    assert_eq!(seek_open_file(0,2,|| Ok(file.clone())), 10);
    assert_eq!(request.report(|| file.stat(), |_,b| {
        assert_eq!(&b[8..], &10u64.to_le_bytes());Ok(())
    }), 0);
    drop(file);
    remove(path);
    assert_eq!(vfs::get_vfs().unwrap().open_file_count(),0);
}

#[test]
fn shared_owner_ledger_retires_actual_vfs_descriptions() {
    let _up = crate::KERNEL.lock().unwrap();
    mount_disk();
    let path = "/persist/description-owner";
    let data = b"shared native open description";
    let (fd, file) = open(path);
    assert_eq!(file.write(data), Ok(data.len()));
    file.fsync().unwrap();
    drop(file);
    vfs::close_fd(fd).unwrap();
    assert_eq!(crate::owner_refs::check_owner_lifecycle("/", path, data), Some(()));
    remove(path);
}

#[test]
fn shared_snapshot_checker_matches_real_v2_and_existing_fsck_wire() {
    use crate::native_call::numbers::EFAULT;
    use crate::native_fsck::{FsckRequest, report_bytes};
    let _kernel = crate::KERNEL.lock().unwrap();
    mount_disk();
    let path = "/persist/snapshot-check";
    let (fd, file) = open(path);
    file.write(b"actual on-disk file").unwrap();
    file.fsync().unwrap();
    drop(file);
    vfs::close_fd(fd).unwrap();
    take_io();
    let before = disk_bytes(PART_START, PART_BLOCKS as usize * BLOCK);
    let native = dunitfs::fsck(DEVICE, PART_START, PART_BLOCKS).unwrap();
    let readonly = crate::dunitfs_readonly::check_partition_snapshot(&before).unwrap();
    assert_eq!(native.verdict.code(), 0);
    assert_eq!((native.primary_ok,native.backup_ok,native.slot_crc_ok,native.generation,native.nodes_total,native.nodes_ok,native.nodes_corrupt,native.duplicate_paths,native.extent_errors,native.bitmap_errors,native.verdict.code()),
        (readonly.primary_ok,readonly.backup_ok,readonly.slot_crc_ok,readonly.generation,readonly.nodes_total,readonly.nodes_ok,readonly.nodes_corrupt,readonly.duplicate_paths,readonly.extent_errors,readonly.bitmap_errors,readonly.verdict.code()));
    assert_eq!(disk_bytes(PART_START, PART_BLOCKS as usize * BLOCK), before);
    assert!(take_io().1.is_empty());
    let bytes = report_bytes(native);
    assert_eq!(&bytes[12..16], &[0;4]);
    assert_eq!(&bytes[52..56], &[0;4]);
    assert_eq!(&bytes[16..24], &native.generation.to_le_bytes());
    assert_eq!(&bytes[24..28], &native.nodes_total.to_le_bytes());
    let request = FsckRequest::validate(0x20_1001, |a,n| {
        assert_eq!((a,n), (0x20_1001,56));Ok(())
    }).unwrap();
    assert!(matches!(FsckRequest::validate(0, |_,_|Err(EFAULT)), Err(EFAULT)));
    assert!(matches!(request.report(|| Ok(native), |_,_| Err(EFAULT)), Err(EFAULT)));
    assert_eq!(request.report(|| Ok(native), |a,b| {
        assert_eq!(a, 0x20_1001);assert_eq!(b, bytes);Ok(())
    }).unwrap().verdict.code(), 0);
    // An undersized or partial sector extent is not interpreted as good data.
    assert!(crate::dunitfs_readonly::check_partition_snapshot(&before[..513]).is_err());
    assert_eq!(crate::dunitfs_readonly::check_partition_snapshot(&before[..512]).unwrap().verdict.code(),2);
    remove(path);
}

#[test]
fn shared_descriptor_slots_and_real_vfs_owner_refs_survive_dup_replace_and_retire() {
    use crate::descriptor_slots::{DescriptorBinding, DescriptorSlot, DescriptorSlots};
    use crate::owner_refs::OwnerRefs;
    struct Entry {
        fd: vfs::FileDescriptor,
        pin: Arc<OpenFile>,
        identity: u64,
    }
    impl DescriptorBinding for Entry {
        fn binding(&self)->u64 { self.identity }
        fn set_binding(&mut self,id:u64) { self.identity=id; }
    }
    let _kernel = crate::KERNEL.lock().unwrap();
    mount_disk();
    let (a, first) = open("/persist/slot-a");
    first.write(b"abcdef").unwrap();
    first.seek(0,0).unwrap();
    let (b, second) = open("/persist/slot-b");
    second.write(b"uvwxyz").unwrap();
    second.seek(0,0).unwrap();
    let mut slots=DescriptorSlots::new();
    let mut refs=OwnerRefs::default();
    assert!(refs.attach_local(a));
    assert!(slots.install(DescriptorSlot::new(0).unwrap(),Entry{fd:a,pin:first.clone(),identity:0}).is_none());
    let original=slots.get(&0).unwrap().identity;
    assert!(!refs.attach_local(a));
    assert!(slots.install(slots.first_free(0).unwrap(),Entry{fd:a,pin:first.clone(),identity:0}).is_none());
    let duplicate=slots.get(&1).unwrap().identity;
    assert_ne!(original,duplicate);
    let mut bytes=[0;2];
    assert_eq!(slots.get_matching(0,original).unwrap().pin.read(&mut bytes),Ok(2));
    assert_eq!(&bytes,b"ab");
    assert_eq!(slots.get_matching(1,duplicate).unwrap().pin.read(&mut bytes),Ok(2));
    assert_eq!(&bytes,b"cd");
    let retired=slots.remove(&0).unwrap();
    assert_eq!(refs.detach_local(retired.fd),Some(false));
    drop(retired);
    assert!(slots.get_matching(0,original).is_none());
    assert!(vfs::pin_file(a).is_ok());
    // Genuine replacement, same numeric slot, new actual open description.
    assert!(refs.attach_local(b));
    let retired=slots.install(DescriptorSlot::new(1).unwrap(),Entry{fd:b,pin:second.clone(),identity:0}).unwrap();
    assert_eq!(retired.fd,a);
    assert_eq!(refs.detach_local(retired.fd),Some(true));
    vfs::close_fd(a).unwrap();
    assert!(vfs::pin_file(a).is_err());
    // Still-valid pin returned to the owner must outlive namespace closure.
    assert_eq!(retired.pin.read(&mut bytes),Ok(2));assert_eq!(&bytes,b"ef");
    drop(retired);drop(first);
    assert!(slots.get_matching(1,duplicate).is_none());
    let new=slots.get(&1).unwrap().identity;
    assert_eq!(slots.get_matching(1,new).unwrap().pin.read(&mut bytes),Ok(2));
    assert_eq!(&bytes,b"uv");
    drop(core::mem::take(&mut slots));drop(second);
    assert_eq!(refs.release_all(),1);
    assert!(slots.get_matching(1,new).is_none());
    assert_eq!(vfs::get_vfs().unwrap().open_file_count(),0);
    remove("/persist/slot-a");remove("/persist/slot-b");
}

#[test]
fn actual_dunitfs_failed_append_keeps_cursor_and_visible_prefix() {
    let _up = crate::KERNEL.lock().unwrap();
    mount_disk();
    let path = "/persist/append-error-cursor";
    let (fd, file) = open(path);
    take_io();
    assert_eq!(file.write(b"abcdefgh"), Ok(8));
    let (_, writes) = take_io();
    assert_eq!(writes.len(), 1);
    let data_lba = writes[0];
    // Dynamic status and actual aliases: a failed append may write a
    // partial physical sector, but must not publish the prospective offset.
    vfs::get_vfs().unwrap().set_append(fd, true).unwrap();
    let alias = file.clone();
    assert_eq!(file.seek(2, 0), Ok(2));
    let old_key = file.mapping_info().unwrap().1.unwrap();
    inject_short_write(data_lba, 3, None);
    assert_eq!(alias.write(b"x"), Err(VfsError::IoError));
    assert_eq!(take_io().1, vec![data_lba]);
    assert_eq!(file.seek(0, 1), Ok(2));
    assert_eq!(alias.stat().unwrap().size, 8);
    assert_ne!(file.mapping_info().unwrap().1.unwrap(), old_key);
    let mut prefix = [0; 8];
    assert_eq!(file.read_at(0, &mut prefix), Ok(8));
    assert_eq!(&prefix, b"abcdefgh");
    assert_eq!(alias.seek(0, 1), Ok(2));
    assert_eq!(alias.write(b"ij"), Ok(2));
    assert_eq!(file.seek(0, 1), Ok(10));

    let flags = OpenFlags::from_bits(OpenFlags::READ_WRITE.bits() | OpenFlags::APPEND.bits());
    let other_fd = vfs::open_path("/", path, flags).unwrap();
    let other = vfs::pin_file(other_fd).unwrap();
    assert_eq!(other.seek(0, 0), Ok(0));
    assert_eq!(other.write(b"kl"), Ok(2));
    assert_eq!(other.seek(0, 1), Ok(12));
    assert_eq!(file.seek(0, 1), Ok(10));
    let mut bytes=[0;12];
    assert_eq!(file.read_at(0, &mut bytes), Ok(12));
    assert_eq!(&bytes,b"abcdefghijkl");
    drop(other);
    drop(alias);
    drop(file);
    vfs::close_fd(other_fd).unwrap();
    vfs::close_fd(fd).unwrap();
    remove(path);
    assert_eq!(vfs::get_vfs().unwrap().open_file_count(), 0);
}

#[test]
fn actual_final_vfs_close_reports_metadata_io_error_and_consumes_descriptor() {
    let _up = crate::KERNEL.lock().unwrap();
    mount_disk();
    let path="/persist/final-close-error";
    let (fd, file)=open(path);
    assert_eq!(file.write(b"close-data"), Ok(10));
    take_io();
    // Global VFS namespace now owns the only description reference. The
    // real backend removes its handle, then its first header write fails.
    drop(file);
    inject_short_write(PRIMARY, 0, Some(BlockError::Io));
    assert_eq!(vfs::close_fd(fd), Err(VfsError::IoError));
    let (_,writes)=take_io();
    assert_eq!(writes.iter().filter(|&&lba| lba==PRIMARY).count(),1);
    assert!(matches!(vfs::pin_file(fd), Err(VfsError::InvalidDescriptor)));
    assert_eq!(vfs::close_fd(fd), Err(VfsError::InvalidDescriptor));
    assert_eq!(vfs::get_vfs().unwrap().open_file_count(),0);

    // Repair via explicit sync using an actual independent description;
    // close error did not leave a retryable old descriptor or double-close.
    let read_fd=vfs::open_path("/",path,OpenFlags::READ).unwrap();
    let read=vfs::pin_file(read_fd).unwrap();
    let mut bytes=[0;10];
    assert_eq!(read.read(&mut bytes),Ok(10));
    assert_eq!(&bytes,b"close-data");
    assert_eq!(read.fsync(),Ok(()));
    drop(read);
    assert_eq!(vfs::close_fd(read_fd),Ok(()));
    remove(path);
    assert_eq!(vfs::get_vfs().unwrap().open_file_count(),0);
}

#[test]
fn actual_vfs_close_respects_live_pins_and_backend_unlink_invalidation() {
    let _up = crate::KERNEL.lock().unwrap();
    mount_disk();
    let path="/persist/close-live-pin";
    let (fd, pin)=open(path);
    assert_eq!(pin.write(b"live"),Ok(4));
    take_io();
    // A real held OpenFile reference outlives the logically closed VFS FD.
    assert_eq!(vfs::close_fd(fd),Ok(()));
    assert_eq!(take_io(),(vec![],vec![]));
    assert!(matches!(vfs::pin_file(fd),Err(VfsError::InvalidDescriptor)));
    let mut bytes=[0;4];
    assert_eq!(pin.read_at(0,&mut bytes),Ok(4));
    assert_eq!(&bytes,b"live");
    assert_eq!(pin.fsync(),Ok(()));
    assert!(!take_io().1.is_empty());
    drop(pin);
    // DunitFS currently invalidates backend handles on unlink. A still
    // present logical descriptor can be closed successfully once.
    let fd=vfs::open_path("/",path,OpenFlags::READ).unwrap();
    remove(path);
    assert_eq!(vfs::close_fd(fd),Ok(()));
    assert_eq!(vfs::close_fd(fd),Err(VfsError::InvalidDescriptor));
    assert_eq!(vfs::get_vfs().unwrap().open_file_count(),0);
}
