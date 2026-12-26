//! External native scope test: actual local redirected descriptors, never
//! ambient VFS IDs or access through a truncated native register.
#![no_std]
#![no_main]
use core::ptr;
use libdunit::{EBADF, SYSCALL_READ, SYSCALL_WRITE};

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! { libdunit::exit(201) }
fn check(ok: bool, code: i32) { if !ok { libdunit::exit(code); } }

#[no_mangle]
extern "C" fn _start(argc: usize, argv: usize, _envp: usize) -> ! {
    check(argc == 1 && argv != 0,202);
    let mut buffer=[0xa5;8];
    // Output descriptors and unowned/local/global numbers are not input
    // authority; high bits must not alias a valid 32-bit slot on ARM.
    for fd in [1,2,3,1024,usize::MAX,1usize<<32] {
        check(libdunit::read(fd,&mut buffer)==EBADF && buffer==[0xa5;8],203);
    }
    for fd in [0,3,1024,usize::MAX,(1usize<<32)|1,(1usize<<32)|2] {
        check(libdunit::write(fd,b"unowned write")==EBADF,204);
    }
    check(libdunit::syscall3(SYSCALL_READ,3,0,1)==EBADF
        && libdunit::syscall3(SYSCALL_WRITE,0,0,1)==EBADF,205);
    check(libdunit::read(0,&mut buffer[..2])==2 && &buffer[..2]==b"fd"
        && buffer[2..]==[0xa5;6],206);
    check(libdunit::read(0,&mut buffer[2..5])==3 && &buffer[..5]==b"fd123",207);
    check(libdunit::read(0,&mut buffer[5..])==0 && buffer[5..]==[0xa5;3],208);
    // Actual scoped anonymous allocation: touch the real mapped page.
    let page=libdunit::vm_map(0,4096,3,34);
    check(page>0,209);
    unsafe {
        let p=page as *mut u64;
        check(ptr::read_volatile(p)==0,210);
        ptr::write_volatile(p,0xfedc_ba98_7654_3210);
        check(ptr::read_volatile(p)==0xfedc_ba98_7654_3210,211);
    }
    check(libdunit::write(1,&buffer[..5])==5,212);
    check(libdunit::write(2,b"separate stderr")==15,213);
    libdunit::exit(0)
}
