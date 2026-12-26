//! Real MemFS writes/truncate under thread-local allocator failure.
use crate::{memfs::MemFs, vfs::{FileSystem, OpenFlags as F, VfsError as E}};
use std::{alloc::{GlobalAlloc, Layout, System}, cell::Cell, ptr};

thread_local! {
    static FAIL_AT_LEAST: Cell<Option<usize>> = const { Cell::new(None) };
}
fn fail_once(size: usize) -> bool {
    FAIL_AT_LEAST.try_with(|limit| {
        if limit.get().is_some_and(|min| size >= min) {
            limit.set(None);
            true
        } else { false }
    }).unwrap_or(false)
}
struct FailureAllocator;
#[global_allocator]
static ALLOCATOR: FailureAllocator = FailureAllocator;
unsafe impl GlobalAlloc for FailureAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if fail_once(layout.size()) { ptr::null_mut() } else { System.alloc(layout) }
    }
    unsafe fn realloc(&self, data: *mut u8, layout: Layout, len: usize) -> *mut u8 {
        if fail_once(len) { ptr::null_mut() } else { System.realloc(data, layout, len) }
    }
    unsafe fn dealloc(&self, data: *mut u8, layout: Layout) {
        System.dealloc(data, layout)
    }
}

#[test]
fn actual_allocation_failure_preserves_size_cursor_data_and_version() {
    let mut fs = MemFs::new();
    let fd = fs.open("/tmp/oom", F::from_bits(F::READ_WRITE.bits() | F::CREATE.bits())).unwrap();
    assert_eq!(fs.write(fd, b"seed"), Ok(4));
    let version = fs.cache_identity(fd);
    let payload = [0x55; 4096];
    FAIL_AT_LEAST.with(|f| f.set(Some(payload.len())));
    let result = fs.write(fd, &payload);
    assert_eq!(FAIL_AT_LEAST.with(Cell::take), None, "failure was not consumed");
    assert_eq!(result, Err(E::OutOfMemory));
    assert_eq!(fs.stat_handle(fd).unwrap().size, 4);
    assert_eq!(fs.seek(fd, 0, 1), Ok(4));
    assert_eq!(fs.cache_identity(fd), version);
    let mut seed = [0; 4];
    assert_eq!(fs.seek(fd, 0, 0), Ok(0));
    assert_eq!(fs.read(fd, &mut seed), Ok(4));
    assert_eq!(&seed, b"seed");
    assert_eq!(fs.write(fd, &payload), Ok(payload.len()));
    let version = fs.cache_identity(fd);
    assert_eq!(fs.seek(fd, 0, 1), Ok(4100));
    FAIL_AT_LEAST.with(|f| f.set(Some(16384)));
    let result = fs.ftruncate_handle(fd, 16384);
    assert_eq!(FAIL_AT_LEAST.with(Cell::take), None, "failure was not consumed");
    assert_eq!(result, Err(E::OutOfMemory));
    assert_eq!(fs.stat_handle(fd).unwrap().size, 4100);
    assert_eq!(fs.seek(fd, 0, 1), Ok(4100));
    assert_eq!(fs.cache_identity(fd), version);
    assert_eq!(fs.seek(fd, 4, 0), Ok(4));
    let mut data = [0; 4096];
    assert_eq!(fs.read(fd, &mut data), Ok(payload.len()));
    assert_eq!(data, payload);
    // Retry really grows the same file and zero-fills only the new bytes.
    assert_eq!(fs.ftruncate_handle(fd, 16384), Ok(()));
    assert_eq!(fs.seek(fd, 0, 1), Ok(4100));
    data.fill(0x77);
    assert_eq!(fs.read(fd, &mut data), Ok(data.len()));
    assert!(data.iter().all(|b| *b == 0));
    let version = fs.cache_identity(fd);
    assert_eq!(fs.seek(fd, i64::MAX, 0), Ok(i64::MAX as u64));
    assert_eq!(fs.write(fd, b"x"), Err(E::FileTooBig));
    assert_eq!(fs.stat_handle(fd).unwrap().size, 16384);
    assert_eq!(fs.seek(fd, 0, 1), Ok(i64::MAX as u64));
    assert_eq!(fs.cache_identity(fd), version);
    fs.close(fd).unwrap();
}
