//! Real external native user programs test the existing Sleep ABI, private
//! scoped owner, actual shared monotonic clock and isolated writable memory.
#![no_std]
use core::ptr;
use libdunit::{syscall1, syscall2, SYSCALL_CLOCK_GET_TIME, SYSCALL_SLEEP};

static mut MARK: u64 = 0;

fn check(ok: bool, code: i32) {
    if !ok {
        libdunit::exit(code);
    }
}

fn now() -> u64 {
    let mut sample = [u64::MAX; 2];
    check(
        syscall2(SYSCALL_CLOCK_GET_TIME, 1, sample.as_mut_ptr() as usize) == 0,
        0x71,
    );
    check(sample[1] < 1_000_000_000, 0x72);
    sample[0]
        .checked_mul(1_000_000_000)
        .and_then(|v| v.checked_add(sample[1]))
        .unwrap_or_else(|| libdunit::exit(0x73))
}

fn sleep(ms: u64, sentinel: u64) {
    let start = now();
    check(syscall1(SYSCALL_SLEEP, ms as usize) == 0, 0x74);
    let elapsed = now()
        .checked_sub(start)
        .unwrap_or_else(|| libdunit::exit(0x75));
    // Independent guest sampling of the actual monotonic clock; never just
    // trust an immediate successful syscall return.
    check(elapsed >= ms * 1_000_000, 0x76);
    check(
        unsafe { ptr::addr_of!(MARK).read_volatile() == sentinel },
        0x77,
    );
}

pub fn run_a() -> ! {
    let seed = 0x1133_5577_99bb_ddff;
    unsafe {
        check(ptr::addr_of!(MARK).read_volatile() == 0, 0x78);
        ptr::addr_of_mut!(MARK).write_volatile(seed);
    }
    sleep(50, seed);
    sleep(250, seed);
    unsafe {
        ptr::addr_of_mut!(MARK).write_volatile(!seed);
    }
    libdunit::exit(53)
}

pub fn run_b() -> ! {
    let seed = 0x2244_6688_aacc_ee00;
    unsafe {
        check(ptr::addr_of!(MARK).read_volatile() == 0, 0x78);
        ptr::addr_of_mut!(MARK).write_volatile(seed);
    }
    check(syscall1(SYSCALL_SLEEP, 0) == 0, 0x79);
    check(libdunit::yield_now() == 0, 0x7a);
    // Keep the peer runnable beyond A's first deadline. Bounded actual
    // volatile work between monotonic samples permits real quantum IRQs.
    // The time predicate avoids assuming a particular interpreter speed.
    let start = now();
    let mut reached = false;
    for _ in 0..32 {
        let mut count = 0u64;
        let counter = ptr::addr_of_mut!(count);
        for _ in 0..8_000_000 {
            unsafe {
                counter.write_volatile(counter.read_volatile() + 1);
            }
        }
        check(count == 8_000_000, 0x7b);
        if now()
            .checked_sub(start)
            .unwrap_or_else(|| libdunit::exit(0x75))
            >= 100_000_000
        {
            reached = true;
            break;
        }
    }
    check(reached, 0x7c);
    sleep(35, seed);
    unsafe {
        ptr::addr_of_mut!(MARK).write_volatile(!seed);
    }
    libdunit::exit(54)
}
