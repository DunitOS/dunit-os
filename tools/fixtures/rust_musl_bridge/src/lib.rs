#![no_std]
#![feature(alloc_error_handler)]
#![allow(unexpected_cfgs)]
#[cfg(not(all(target_arch = "x86_64", target_os = "dunit", target_env = "musl")))]
compile_error!("Requires the explicit native Dunit Rust target");

extern crate alloc;
use alloc::{format, vec, vec::Vec};
use core::{
    alloc::{GlobalAlloc, Layout},
    ffi::{c_int, c_void},
    hint::black_box,
    ptr,
};

const _: () = {
    assert!(core::mem::size_of::<c_int>() == 4);
    assert!(core::mem::size_of::<isize>() == 8);
};

unsafe extern "C" {
    fn posix_memalign(out: *mut *mut c_void, align: usize, size: usize) -> c_int;
    fn free(p: *mut c_void);
    fn write(fd: c_int, data: *const u8, size: usize) -> isize;
    fn _exit(status: c_int) -> !;
}

struct Musl;
unsafe impl GlobalAlloc for Musl {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let mut p: *mut c_void = ptr::null_mut();
        let align = layout.align().max(core::mem::size_of::<usize>());
        if unsafe { posix_memalign(&mut p, align, layout.size().max(1)) } != 0 {
            return ptr::null_mut();
        }
        p.cast()
    }
    unsafe fn dealloc(&self, p: *mut u8, _: Layout) {
        unsafe { free(p.cast()) }
    }
}

#[global_allocator]
static ALLOC: Musl = Musl;
#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    unsafe { _exit(101) }
}
#[alloc_error_handler]
fn oom(_: Layout) -> ! {
    unsafe { _exit(102) }
}

#[repr(align(64))]
struct Wide([u8; 64]);

#[no_mangle]
pub extern "C" fn dunit_rust_transaction(fd: c_int, seed: u32) -> c_int {
    if !(4..=u32::MAX - 7).contains(&seed) {
        return 11;
    }
    let mut values = vec![seed + 3, seed - 4, seed, seed + 7];
    black_box(&mut values);
    values.sort_unstable();
    let mut aligned = Vec::with_capacity(2);
    aligned.push(Wide([0x5a; 64]));
    black_box(&mut aligned);
    if aligned.as_ptr() as usize % 64 != 0 || aligned[0].0[63] != 0x5a {
        return 12;
    }
    let msg = format!(
        "dunit-rust:{},{},{},{}:64:é\n",
        values[0], values[1], values[2], values[3]
    );
    let mut bytes = msg.as_bytes();
    while !bytes.is_empty() {
        let n = unsafe { write(fd, bytes.as_ptr(), bytes.len()) };
        if n <= 0 || n as usize > bytes.len() {
            return 13;
        }
        bytes = &bytes[n as usize..];
    }
    0
}
