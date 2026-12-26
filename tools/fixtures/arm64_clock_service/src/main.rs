//! External native ClockGetTime proof for the private owned ELF address space.
//! Real syscall wrapper and readback; does not depend on scheduler or fake PID.
#![no_std]
#![no_main]

use core::ptr;
use libdunit::{EFAULT, EINVAL, EOPNOTSUPP, SYSCALL_CLOCK_GET_TIME};

#[repr(C, align(4096))]
struct Page([u8; 4096]);
// A whole aligned final BSS page. Native proof checks that the next page is
// unmapped by requiring EFAULT and unchanged last eight writable bytes.
#[no_mangle]
static mut CLOCK_LAST_PAGE: Page = Page([0; 4096]);

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    libdunit::exit(0x90)
}

fn clock(id: usize, address: usize) -> isize {
    libdunit::syscall2(SYSCALL_CLOCK_GET_TIME, id, address)
}
fn check(ok: bool, code: i32) {
    if !ok {
        libdunit::exit(code);
    }
}
fn ns(seconds: u64, nanos: u64) -> Option<u64> {
    if nanos >= 1_000_000_000 {
        None
    } else {
        seconds.checked_mul(1_000_000_000)?.checked_add(nanos)
    }
}

#[no_mangle]
pub extern "C" fn _start(_argc: usize, _argv: usize, _envp: usize) -> ! {
    // Successful aligned output. Check both transferred words.
    let mut a = [u64::MAX; 2];
    let out = a.as_mut_ptr();
    check(clock(1, out as usize) == 0, 0x91);
    let first = unsafe { ns(ptr::read_volatile(out), ptr::read_volatile(out.add(1))) };
    check(first.is_some_and(|v| v > 0), 0x92);

    // Successful unaligned byte buffer; ensure adjoining bytes are untouched.
    let mut b = [0xa5u8; 18];
    let start = b.as_mut_ptr();
    check(clock(1, unsafe { start.add(1) } as usize) == 0, 0x93);
    let sec = u64::from_le_bytes(b[1..9].try_into().unwrap());
    let nanos = u64::from_le_bytes(b[9..17].try_into().unwrap());
    check(
        ns(sec, nanos).is_some_and(|v| v > first.unwrap()) && b[0] == 0xa5 && b[17] == 0xa5,
        0x94,
    );

    let mut sentinel = [0x1122_3344_5566_7788u64, 0xaabb_ccdd_eeff_0011];
    let untouched = sentinel;
    check(
        clock(2, sentinel.as_mut_ptr() as usize) == EINVAL && sentinel == untouched,
        0x95,
    );
    check(
        clock(0, sentinel.as_mut_ptr() as usize) == EOPNOTSUPP && sentinel == untouched,
        0x96,
    );
    check(clock(1, 0) == EFAULT, 0x97);
    check(clock(1, usize::MAX - 7) == EFAULT, 0x98);
    check(clock(1, _start as *const () as usize) == EFAULT, 0x99);

    unsafe {
        let last = ptr::addr_of_mut!(CLOCK_LAST_PAGE)
            .cast::<u8>()
            .add(4088)
            .cast::<u64>();
        const BEFORE: u64 = 0x4567_89ab_cdef_0123;
        ptr::write_volatile(last, BEFORE);
        check(
            clock(1, last as usize) == EFAULT && ptr::read_volatile(last) == BEFORE,
            0x9a,
        );
    }
    libdunit::exit(44)
}
