//! Genuine endless short valid native calls must not bypass the finite
//! job's real syscall-count bound by continually refreshing entry timers.
#![no_std]
#![no_main]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    libdunit::exit(201)
}
#[no_mangle]
extern "C" fn _start() -> ! {
    let own = libdunit::get_pid();
    if own == 0 {
        libdunit::exit(202);
    }
    loop {
        if libdunit::get_pid() != own {
            libdunit::exit(203);
        }
    }
}
