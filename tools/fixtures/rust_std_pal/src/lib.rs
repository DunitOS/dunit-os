#![no_std]
#![feature(alloc_error_handler)]
#![allow(unexpected_cfgs)]
#[cfg(not(all(target_arch = "x86_64", target_os = "dunit", target_env = "musl")))]
compile_error!("Requires the explicit native Dunit Rust target");
extern crate alloc;
use alloc::vec;
use core::{alloc::{GlobalAlloc, Layout}, hint::black_box};
#[path = "../upstream/library/std/src/sys/alloc/dunit.rs"]
mod dunit_alloc;
#[path = "../upstream/library/std/src/sys/pal/dunit_abi.rs"]
mod dunit_abi;
unsafe extern "C" { fn _exit(status: i32) -> !; }
struct System;
unsafe impl GlobalAlloc for System {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 { unsafe { dunit_alloc::alloc(layout) } }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 { unsafe { dunit_alloc::alloc_zeroed(layout) } }
    unsafe fn realloc(&self, p: *mut u8, layout: Layout, n: usize) -> *mut u8 { unsafe { dunit_alloc::realloc(p, layout, n) } }
    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) { unsafe { dunit_alloc::dealloc(p, layout) } }
}
#[global_allocator] static ALLOCATOR: System = System;
#[panic_handler] fn panic(_: &core::panic::PanicInfo<'_>) -> ! { unsafe { _exit(101) } }
#[alloc_error_handler] fn oom(_: Layout) -> ! { unsafe { _exit(102) } }
#[no_mangle]
pub extern "C" fn rust_pal_test(read_fd: i32, write_fd: i32, closed_fd: i32) -> i32 {
    let old = Layout::from_size_align(83, 4096).unwrap();
    unsafe {
        let p = dunit_alloc::alloc_zeroed(old);
        if p.is_null() { return 11; }
        if p as usize % 4096 != 0 || !core::slice::from_raw_parts(p, 83).iter().all(|&b|b==0) { return 12; }
        for i in 0..83 { p.add(i).write((i as u8)^0xa5); }
        let q = dunit_alloc::realloc(p, old, 257);
        if q.is_null() { dunit_alloc::dealloc(p, old); return 13; }
        let grown = Layout::from_size_align(257, 4096).unwrap();
        if q as usize % 4096 != 0 || !core::slice::from_raw_parts(q, 83).iter().enumerate().all(|(i,&b)|b==(i as u8)^0xa5) { return 14; }
        // Invalid Layout must preserve original allocation (no large allocation).
        if !dunit_alloc::realloc(q, grown, usize::MAX).is_null() { return 15; }
        if q.read() != 0xa5 { return 16; }
        let r = dunit_alloc::realloc(q, grown, 17);
        if r.is_null() { dunit_alloc::dealloc(q, grown); return 17; }
        if r as usize % 4096 != 0 || !core::slice::from_raw_parts(r, 17).iter().enumerate().all(|(i,&b)|b==(i as u8)^0xa5) { return 18; }
        dunit_alloc::dealloc(r, Layout::from_size_align(17,4096).unwrap());
    }
    let mut v = vec![0u8; 3];
    for i in 0..2000 { v.push((i & 255) as u8); }
    black_box(&mut v);
    if v.len()!=2003 || v[3]!=0 || v[2002]!=207 { return 19; }
    let msg = "dunit-pal:é".as_bytes();
    if dunit_abi::write_fd(write_fd,msg)!=Ok(msg.len()) { return 20; }
    let mut got = [0u8; 32];
    if dunit_abi::read_fd(read_fd,&mut got)!=Ok(msg.len()) || &got[..msg.len()]!=msg { return 21; }
    if dunit_abi::read_fd(closed_fd,&mut got)!=Err(dunit_abi::EBADF) || dunit_abi::errno()!=dunit_abi::EBADF { return 22; }
    if dunit_abi::write_fd(closed_fd,msg)!=Err(dunit_abi::EBADF) { return 23; }
    let mut err = [0u8; 128];
    let Ok(n)=dunit_abi::error_message(dunit_abi::EBADF,&mut err) else { return 24; };
    if &err[..n]!=b"Bad file descriptor" { return 25; }
    let mut tiny=[0u8;1];
    if dunit_abi::error_message(dunit_abi::EBADF,&mut tiny).is_ok() { return 26; }
    dunit_abi::set_errno(dunit_abi::EINTR);
    if dunit_abi::errno()!=dunit_abi::EINTR { return 27; }
    0
}
#[no_mangle]
pub extern "C" fn rust_pal_errno_set(code: i32) -> i32 {
    dunit_abi::set_errno(code); dunit_abi::errno()
}
#[no_mangle]
pub extern "C" fn rust_pal_errno_get() -> i32 { dunit_abi::errno() }
