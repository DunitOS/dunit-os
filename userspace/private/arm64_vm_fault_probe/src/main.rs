//! Private external ARM EL0 access fixture; not a release application.
//! Kernel supplies a target user VA, access operation and expected byte.
#![no_std]
#![no_main]

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    libdunit::exit(0x78)
}

#[no_mangle]
pub extern "C" fn _start(target: usize, mode: usize, expected: usize) -> ! {
    if expected > 255 || mode > 1 {
        libdunit::exit(0x79);
    }
    // Real normal EL0 loads/stores. Assembly avoids creating any Rust
    // reference to an intentionally inaccessible address in fault trials.
    let observed: u32;
    unsafe {
        if mode == 1 {
            core::arch::asm!("strb {byte:w}, [{address}]",
                byte=in(reg) expected as u32, address=in(reg) target, options(nostack));
        }
        core::arch::asm!("ldrb {byte:w}, [{address}]",
            byte=out(reg) observed, address=in(reg) target, options(nostack));
    }
    libdunit::exit(if observed as usize != expected {
        0x77
    } else if mode == 0 {
        45
    } else {
        46
    })
}
