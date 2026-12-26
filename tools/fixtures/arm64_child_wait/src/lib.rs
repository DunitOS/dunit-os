//! Two independently linked native SDK executables. Trusted boot metadata
//! loads both actual images as parent/child; neither fabricates a PID or
//! depends on a new Spawn ABI.
#![no_std]
use core::ptr;
use libdunit::{WaitStatus, EAGAIN, ECHILD, EFAULT, SYSCALL_WAIT_PROCESS};

fn check(ok: bool, code: i32) {
    if !ok {
        libdunit::exit(code);
    }
}
fn sentinel() -> WaitStatus {
    WaitStatus {
        kind: -123,
        code: 0x1234_5678,
    }
}
fn untouched(status: &WaitStatus) -> bool {
    status.kind == -123 && status.code == 0x1234_5678
}

fn input_and_heap(id: u32) -> ([u8; 5], usize) {
    let mut input = [0; 5];
    check(
        libdunit::read(0, &mut input) == 5 && &input == b"wait!",
        201,
    );
    check(libdunit::read(0, &mut [0u8; 1]) == 0, 202);
    let mut cwd = [0xa5; 8];
    check(
        libdunit::getcwd(&mut cwd) == 1 && &cwd[..2] == b"/\0" && cwd[2] == 0xa5,
        203,
    );
    let page = libdunit::vm_map(0, 4096, 3, 34);
    check(page > 0, 204);
    unsafe {
        let p = page as *mut u32;
        check(ptr::read_volatile(p) == 0, 205);
        ptr::write_volatile(p, id);
        check(ptr::read_volatile(p) == id, 206);
    }
    (input, page as usize)
}

pub fn child() -> ! {
    let id = libdunit::get_pid();
    check(id != 0, 207);
    let mut status = sentinel();
    // A real child cannot consume another task's exit as a parent.
    check(
        libdunit::wait(0, &mut status) == ECHILD && untouched(&status),
        208,
    );
    let (input, _) = input_and_heap(id);
    let mut out = [0u8; 13];
    out[..4].copy_from_slice(b"CHLD");
    out[4..8].copy_from_slice(&id.to_le_bytes());
    out[8..].copy_from_slice(&input);
    check(libdunit::write(1, &out) == 13, 209);
    check(libdunit::get_pid() == id, 210);
    libdunit::exit(37)
}

pub fn parent() -> ! {
    // This is the first actual native call in the parent, before the child
    // has completed. Existing WaitProcess is nonblocking, not fake park.
    let mut status = sentinel();
    check(
        libdunit::wait(0, &mut status) == EAGAIN && untouched(&status),
        211,
    );
    let id = libdunit::get_pid();
    check(id != 0, 212);
    check(
        libdunit::wait(id, &mut status) == ECHILD && untouched(&status),
        213,
    );
    check(
        libdunit::wait(u32::MAX, &mut status) == ECHILD && untouched(&status),
        214,
    );
    let (input, page) = input_and_heap(id);
    // Actual bounded cooperative handoffs give the separately rooted
    // child time to complete its finite SDK work and terminal cleanup.
    for _ in 0..24 {
        check(libdunit::yield_now() == 0, 215);
    }
    // First four status bytes are mapped and next page is absent.
    // Failed full-span copy must not overwrite those four bytes or
    // consume the now-terminal child result.
    let crossing = page + 4096 - 4;
    unsafe {
        ptr::write_volatile(crossing as *mut u32, 0xc0de_cafe);
    }
    check(
        libdunit::syscall2(SYSCALL_WAIT_PROCESS, 0, crossing) == EFAULT,
        216,
    );
    check(
        unsafe { ptr::read_volatile(crossing as *const u32) } == 0xc0de_cafe,
        217,
    );
    check(
        libdunit::syscall2(SYSCALL_WAIT_PROCESS, 0, 0) == EFAULT,
        218,
    );
    check(untouched(&status), 219);
    let waited = libdunit::wait(0, &mut status);
    check(
        waited > 0 && waited as u32 != id && status.kind == 0 && status.code == 37,
        220,
    );
    let child_id = waited as u32;
    let mut again = sentinel();
    check(
        libdunit::wait(child_id, &mut again) == ECHILD && untouched(&again),
        221,
    );
    check(
        libdunit::wait(0, &mut again) == ECHILD && untouched(&again),
        222,
    );
    check(unsafe { ptr::read_volatile(page as *const u32) } == id, 223);
    let mut out = [0u8; 25];
    out[..4].copy_from_slice(b"PARN");
    out[4..8].copy_from_slice(&id.to_le_bytes());
    out[8..12].copy_from_slice(&child_id.to_le_bytes());
    out[12..16].copy_from_slice(&status.kind.to_le_bytes());
    out[16..20].copy_from_slice(&status.code.to_le_bytes());
    out[20..].copy_from_slice(&input);
    check(libdunit::write(1, &out) == 25, 224);
    check(libdunit::get_pid() == id, 225);
    libdunit::exit(0)
}
