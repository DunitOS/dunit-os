//! Private EL0 native boundary proof; not an ordinary userspace service.
//! SVC with unknown numeric ID and defined-but-unavailable AbiQuery must both
//! return real ENOSYS, with original arguments captured at the vector boundary.
#![no_std]
#![no_main]

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    libdunit::exit(0x72)
}

#[no_mangle]
pub extern "C" fn _start(_argc: usize, _argv: usize, _envp: usize) -> ! {
    let unknown = libdunit::syscall6(
        usize::MAX,
        0x1122_3344_5566_7788,
        0x2233_4455_6677_8899,
        0x3344_5566_7788_99aa,
        0x4455_6677_8899_aabb,
        0x5566_7788_99aa_bbcc,
        0x6677_8899_aabb_ccdd,
    );
    if unknown != libdunit::ENOSYS {
        libdunit::exit(0x71);
    }
    let defined = libdunit::syscall6(libdunit::SYSCALL_ABI_QUERY, 0, 0, 0, 0, 0, 0);
    libdunit::exit(if defined == libdunit::ENOSYS {
        42
    } else {
        0x73
    })
}
