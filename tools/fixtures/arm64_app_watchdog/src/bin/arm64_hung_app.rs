//! Actual nonreturning EL0 entry; only a genuine watchdog IRQ can stop it.
#![no_std]
#![no_main]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    loop {
        core::hint::spin_loop();
    }
}
#[no_mangle]
extern "C" fn _start() -> ! {
    loop {
        core::hint::spin_loop();
    }
}
