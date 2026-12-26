//! Private qualification of the same scoped open description across
//! Seek, Fstat and Read. Real native SVC through libdunit; no process FD emulation.
#![no_std]
#![no_main]
use core::ptr;
use libdunit::{EBADF, EFAULT, EINVAL, SYSCALL_FSTAT, SYSCALL_READ, SYSCALL_SEEK};
#[repr(C, align(4096))]
struct Page([u8; 4096]);
#[no_mangle]
static mut META_LAST_PAGE: Page = Page([0; 4096]);

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    libdunit::exit(0xb0)
}
fn seek(fd: usize, offset: i64, whence: usize) -> isize {
    libdunit::syscall3(SYSCALL_SEEK, fd, offset as usize, whence)
}
fn stat(fd: usize, address: usize) -> isize {
    libdunit::syscall2(SYSCALL_FSTAT, fd, address)
}
fn read(fd: usize, address: usize, count: usize) -> isize {
    libdunit::syscall3(SYSCALL_READ, fd, address, count)
}
fn check(ok: bool, code: i32) {
    if !ok {
        libdunit::exit(code);
    }
}
#[no_mangle]
extern "C" fn _start(fd: usize, _: usize, _: usize) -> ! {
    // Explicit ABI bytes at an unaligned address, including zero padding.
    let mut out = [0xa5; 18];
    let address = out.as_mut_ptr() as usize + 1;
    const FILE_STAT: [u8;16] = [1,0,0,0,0,0,0,0,64,0,0,0,0,0,0,0];
    check(stat(fd, address) == 0 && out[1..17] == FILE_STAT && out[0] == 0xa5 && out[17] == 0xa5, 0xb1);
    out.fill(0xa5);
    check(stat(fd + 1, address) == EBADF && out == [0xa5;18], 0xb2);
    check(stat(fd, 0) == EFAULT, 0xb3);
    check(stat(fd, usize::MAX - 7) == EFAULT, 0xb4);
    check(stat(fd, _start as *const () as usize) == EFAULT, 0xb5);
    unsafe {
        // Crosses from mapped RW to an unmapped page. Nothing may change
        // in the writable prefix when the complete output cannot be copied.
        let last = ptr::addr_of_mut!(META_LAST_PAGE).cast::<u8>().add(4088).cast::<u64>();
        const BEFORE: u64 = 0xfedc_ba98_7654_3210;
        ptr::write_volatile(last, BEFORE);
        check(stat(fd, last as usize) == EFAULT && ptr::read_volatile(last) == BEFORE, 0xb6);
    }
    check(seek(fd, 10, 0) == 10, 0xb7);
    check(seek(fd, 5, 1) == 15, 0xb8);
    check(seek(fd, -4, 2) == 60, 0xb9);
    check(seek(fd + 1, 0, 0) == EBADF, 0xba);
    check(seek(fd, -61, 1) == EINVAL, 0xbb);
    check(seek(fd, i64::MAX, 1) == EINVAL, 0xbc);
    check(seek(fd, 0, 3) == EINVAL, 0xbd);
    // Fstat must not modify the cursor. Read the actual final four bytes.
    check(stat(fd, address) == 0 && out[1..17] == FILE_STAT, 0xbe);
    out.fill(0xa5);
    check(read(fd, address, 8) == 4 && out[1..5] == [61,62,63,64] && out[0] == 0xa5 && out[5..] == [0xa5;13], 0xbf);
    check(seek(fd, 0, 1) == 64, 0xc0);
    check(read(fd, address, 1) == 0, 0xc1);
    check(seek(fd, 1, 0) == 1, 0xc2);
    check(read(fd, address, 2) == 2 && out[1..3] == [2,3], 0xc3);
    libdunit::exit(47)
}
