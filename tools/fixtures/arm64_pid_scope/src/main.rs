//! Real external SDK proof of the selected private task owner's identity.
//! Expected ID comes from the actual registry evidence, never hardcoded.
#![no_std]
#![no_main]
use core::ptr;
use libdunit::SYSCALL_GET_PID;

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    libdunit::exit(201)
}
fn check(ok: bool, code: i32) {
    if !ok {
        libdunit::exit(code);
    }
}

#[no_mangle]
extern "C" fn _start(argc: usize, argv: usize, _envp: usize) -> ! {
    check(argc == 1 && argv != 0, 202);
    let id = libdunit::get_pid();
    check(
        id != 0 && libdunit::syscall0(SYSCALL_GET_PID) == id as isize,
        203,
    );
    let mut input = [0; 6];
    check(
        libdunit::read(0, &mut input) == 6 && &input == b"native",
        204,
    );
    check(libdunit::read(0, &mut [0u8; 1]) == 0, 205);
    let mut cwd = [0xa5; 8];
    check(
        libdunit::getcwd(&mut cwd) == 1 && &cwd[..2] == b"/\0" && cwd[2] == 0xa5,
        206,
    );
    let page = libdunit::vm_map(0, 4096, 3, 34);
    check(page > 0, 207);
    unsafe {
        let p = page as *mut u32;
        check(ptr::read_volatile(p) == 0, 208);
        ptr::write_volatile(p, id);
        check(ptr::read_volatile(p) == id, 209);
    }
    check(libdunit::get_pid() == id, 210);
    let mut out = [0u8; 14];
    out[..4].copy_from_slice(b"PID1");
    out[4..8].copy_from_slice(&id.to_le_bytes());
    out[8..].copy_from_slice(&input);
    check(libdunit::write(1, &out) == out.len() as isize, 211);
    check(libdunit::get_pid() == id, 212);
    libdunit::exit(0)
}
