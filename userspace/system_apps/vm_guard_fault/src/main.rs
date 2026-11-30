#![no_std]
#![no_main]

use core::panic::PanicInfo;

#[panic_handler]
fn panic(_: &PanicInfo) -> ! { loop { core::hint::spin_loop(); } }

#[no_mangle]
pub extern "C" fn _start(argc: usize) -> ! {
    let flags = libdunit::VM_MAP_PRIVATE | libdunit::VM_MAP_ANONYMOUS;
    let (prot, flags) = if argc >= 3 {
        (0, flags)
    } else {
        (libdunit::VM_PROT_READ | libdunit::VM_PROT_WRITE, flags | libdunit::VM_MAP_GUARD)
    };
    let mapped = libdunit::vm_map(
        0, 4096, prot, flags,
    );
    if mapped < 0 { libdunit::exit(2); }
    let blocked = match argc {
        0 | 1 => mapped as usize - 4096,
        2 => mapped as usize + 4096,
        _ => mapped as usize,
    };
    unsafe { (blocked as *mut u8).write_volatile(1); }
    libdunit::exit(3)
}
