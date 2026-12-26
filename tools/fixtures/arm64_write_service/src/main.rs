//! Private shared Write proof against two actual unmounted MemFS handles.
//! First is write-only, second read-only. No mounted VFS or fake Process FD.
#![no_std]
#![no_main]
use core::ptr;
use libdunit::{EACCES, EBADF, EFAULT, EINVAL, SYSCALL_WRITE};

#[repr(C, align(4096))]
struct Page([u8; 4096]);
#[no_mangle]
static mut WRITE_LAST_PAGE: Page = Page([0; 4096]);

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    libdunit::exit(0xb0)
}
fn write(fd: usize, address: usize, count: usize) -> isize {
    libdunit::syscall3(SYSCALL_WRITE, fd, address, count)
}
fn check(ok: bool, code: i32) {
    if !ok {
        libdunit::exit(code);
    }
}

#[no_mangle]
pub extern "C" fn _start(writer: usize, reader: usize, _envp: usize) -> ! {
    let source = b"first::";
    check(
        writer != reader && write(writer, source.as_ptr() as usize, source.len()) == 7,
        0xb1,
    );
    // Actual user stack memory, deliberately offset by one byte.
    let mut next = *b"@second!";
    unsafe {
        ptr::write_volatile(next.as_mut_ptr(), b'@');
    }
    check(
        write(writer, unsafe { next.as_ptr().add(1) } as usize, 6) == 6,
        0xb2,
    );
    let other = writer.max(reader) + 1;
    check(write(other, source.as_ptr() as usize, 1) == EBADF, 0xb3);
    check(write(reader, source.as_ptr() as usize, 1) == EACCES, 0xb4);
    check(
        write(writer, source.as_ptr() as usize, 65537) == EINVAL,
        0xb5,
    );
    check(write(writer, 0, 1) == EFAULT, 0xb6);
    // Source crosses a real final writable page and next unmapped page. No
    // partial input may escape to the backend after the late page fault.
    unsafe {
        let last = ptr::addr_of_mut!(WRITE_LAST_PAGE)
            .cast::<u8>()
            .add(4088)
            .cast::<u64>();
        ptr::write_volatile(last, 0xdead_beef_f00d_cafe);
        check(write(writer, last as usize, 16) == EFAULT, 0xb7);
    }
    check(write(writer, 0, 0) == 0, 0xb8);
    let last = b":done";
    check(write(writer, last.as_ptr() as usize, last.len()) == 5, 0xb9);
    libdunit::exit(46)
}
