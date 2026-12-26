//! An actual static SDK workload exceeds the old whole-job 250ms budget
//! through many short native entries. No host sleep or fake time estimate.
#![no_std]
#![no_main]
use core::ptr;
use libdunit::{syscall2, SYSCALL_CLOCK_GET_TIME};

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    libdunit::exit(201)
}
fn check(ok: bool, code: i32) {
    if !ok {
        libdunit::exit(code);
    }
}
fn now() -> u64 {
    let mut stamp = [u64::MAX; 2];
    check(
        syscall2(SYSCALL_CLOCK_GET_TIME, 1, stamp.as_mut_ptr() as usize) == 0,
        202,
    );
    check(stamp[1] < 1_000_000_000, 203);
    stamp[0]
        .checked_mul(1_000_000_000)
        .and_then(|v| v.checked_add(stamp[1]))
        .unwrap_or_else(|| libdunit::exit(204))
}

#[no_mangle]
extern "C" fn _start(argc: usize, argv: usize, _envp: usize) -> ! {
    check(argc == 1 && argv != 0, 205);
    let id = libdunit::get_pid();
    check(id != 0, 206);
    let mut input = [0u8; 8];
    check(
        libdunit::read(0, &mut input) == 8 && &input == b"watchdog",
        207,
    );
    let page = libdunit::vm_map(0, 4096, 3, 34);
    check(page > 0, 208);
    unsafe {
        let p = page as *mut u32;
        check(ptr::read_volatile(p) == 0, 209);
        ptr::write_volatile(p, id);
    }
    let start = now();
    let mut elapsed = 0;
    for _ in 0..96 {
        // Genuine bounded volatile work, one real monotonic syscall per
        // short chunk. Clock source is the actual admitted shared service.
        let mut count = 0u64;
        let counter = ptr::addr_of_mut!(count);
        for _ in 0..6_000_000 {
            unsafe {
                counter.write_volatile(counter.read_volatile() + 1);
            }
        }
        check(count == 6_000_000, 210);
        elapsed = now()
            .checked_sub(start)
            .unwrap_or_else(|| libdunit::exit(211));
        if elapsed >= 400_000_000 {
            break;
        }
    }
    check(elapsed >= 400_000_000, 212);
    check(
        unsafe { ptr::read_volatile(page as *const u32) } == id && libdunit::get_pid() == id,
        213,
    );
    let mut out = [0u8; 24];
    out[..4].copy_from_slice(b"LONG");
    out[4..12].copy_from_slice(&elapsed.to_le_bytes());
    out[12..16].copy_from_slice(&id.to_le_bytes());
    out[16..].copy_from_slice(&input);
    check(libdunit::write(1, &out) == 24, 214);
    libdunit::exit(0)
}
