//! Private EL0 watchdog proof: a looping fixture must be retired on the
//! architectural timer IRQ. No device, process, or privileged access.
#![no_std]
#![no_main]

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    libdunit::exit(0x76)
}

#[no_mangle]
pub extern "C" fn _start() -> ! {
    loop {
        core::hint::spin_loop();
    }
}
