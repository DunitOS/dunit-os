#![no_std]
#![no_main]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    libdunit::exit(0x7f)
}
#[no_mangle]
extern "C" fn _start(argc: usize, argv: usize, _envp: usize) -> ! {
    if argc != 1 || argv == 0 {
        libdunit::exit(0x7e);
    }
    arm64_child_wait::parent()
}
