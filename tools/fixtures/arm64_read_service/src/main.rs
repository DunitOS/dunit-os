//! Private shared VFS Read qualification; input descriptor is the authentic
//! grant made for the sole archive file, not a production process FD table.
#![no_std]
#![no_main]
use core::ptr;
use libdunit::{EBADF, EFAULT, EINVAL, SYSCALL_READ};
#[repr(C, align(4096))]
struct Page([u8; 4096]);
#[no_mangle]
static mut READ_LAST_PAGE: Page = Page([0; 4096]);

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    libdunit::exit(0xa0)
}
fn read(fd: usize, address: usize, count: usize) -> isize {
    libdunit::syscall3(SYSCALL_READ, fd, address, count)
}
fn check(ok: bool, code: i32) {
    if !ok {
        libdunit::exit(code);
    }
}
fn expected(bytes: &[u8], start: u8) -> bool {
    bytes.iter().enumerate().all(|(i, &b)| b == start + i as u8)
}
#[no_mangle]
pub extern "C" fn _start(fd: usize, _argv: usize, _envp: usize) -> ! {
    let mut out = [0xa5; 64];
    check(
        read(fd, out.as_mut_ptr() as usize, 8) == 8
            && expected(&out[..8], 1)
            && out[8..].iter().all(|&b| b == 0xa5),
        0xa1,
    );
    out.fill(0xa5);
    check(
        read(fd, out.as_mut_ptr() as usize, 6) == 6
            && expected(&out[..6], 9)
            && out[6..].iter().all(|&b| b == 0xa5),
        0xa2,
    );
    out.fill(0xa5);
    // Caller has authority only over exactly its actual grant, never other
    // global VFS namespace descriptor values.
    check(
        read(fd + 1, out.as_mut_ptr() as usize, 1) == EBADF && out.iter().all(|&b| b == 0xa5),
        0xa3,
    );
    check(
        read(fd, out.as_mut_ptr() as usize, 65537) == EINVAL && out.iter().all(|&b| b == 0xa5),
        0xa4,
    );
    check(read(fd, 0, 1) == EFAULT, 0xa5);
    // The destination straddles the last writable image page and an unmapped
    // page. Rejected copy must leave the entire writable prefix unchanged.
    unsafe {
        let last = ptr::addr_of_mut!(READ_LAST_PAGE)
            .cast::<u8>()
            .add(4088)
            .cast::<u64>();
        const BEFORE: u64 = 0xfedc_ba98_7654_3210;
        ptr::write_volatile(last, BEFORE);
        check(
            read(fd, last as usize, 16) == EFAULT && ptr::read_volatile(last) == BEFORE,
            0xa6,
        );
    }
    // Existing VFS semantics advance its open-description cursor after the
    // completed backend read, even if the user output copy fails.
    check(
        read(fd, out.as_mut_ptr() as usize, 64) == 34
            && expected(&out[..34], 31)
            && out[34..].iter().all(|&b| b == 0xa5),
        0xa7,
    );
    out.fill(0xa5);
    check(read(fd, 0, 0) == 0 && out.iter().all(|&b| b == 0xa5), 0xa8);
    check(
        read(fd, out.as_mut_ptr() as usize, 16) == 0 && out.iter().all(|&b| b == 0xa5),
        0xa9,
    );
    libdunit::exit(45)
}
