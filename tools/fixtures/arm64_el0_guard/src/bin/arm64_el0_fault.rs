//! Private EL0 isolation proof. The ARM boot UART is intentionally outside
//! the fixture's isolated user root; if this read succeeds the proof fails.
#![no_std]
#![no_main]

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    libdunit::exit(0x74)
}

#[no_mangle]
pub extern "C" fn _start() -> ! {
    // Deliberately test the *unmapped* low kernel UART VA. The expected lower
    // EL translation fault is captured by the private kernel continuation.
    // Use the architectural load directly; an intentionally faulting Rust
    // pointer dereference is not a valid language-level memory operation.
    unsafe {
        core::arch::asm!("ldrb wzr, [{address}]", address = in(reg) 0x10000usize, options(nostack));
    }
    libdunit::exit(0x75)
}
