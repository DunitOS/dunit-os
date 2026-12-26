#![no_std]
#![no_main]

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    libdunit::exit(0x7f)
}

#[no_mangle]
pub extern "C" fn _start() -> ! {
    arm64_switch_pair::run(0x1133_5577_99bb_ddff, 51)
}
