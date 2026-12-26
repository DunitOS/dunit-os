//! Real native Rust libdunit startup test, private QEMU fixture only.
//! Do not enable as desktop or production Minimal app.
#![no_std]
#![no_main]
use libdunit::{RawArgv, RawEnvp};

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    libdunit::exit(0x82)
}

fn check(ok: bool, code: i32) {
    if !ok {
        libdunit::exit(code);
    }
}

#[no_mangle]
pub extern "C" fn _start(argc: usize, argv: RawArgv, envp: RawEnvp) -> ! {
    let a = argv as usize;
    let e = envp as usize;
    const LOW: usize = 0x0000_7fff_fffe_f000;
    const TOP: usize = 0x0000_7fff_ffff_f000;
    check(
        argc == 3
            && LOW + 8 <= a
            && a < TOP - 64
            && e <= TOP - 144
            && e == a + 32
            && (a - 8) % 16 == 0,
        0x83,
    );
    // Runtime uses the same native extern 'C' entry arguments as real SDK apps.
    libdunit::init_runtime(argc, argv, envp);
    check(
        libdunit::argc() == 3
            && libdunit::arg(0) == Some("el0-stack")
            && libdunit::arg(1) == Some("alpha")
            && libdunit::arg(2) == Some("")
            && libdunit::arg(3) == None
            && libdunit::getenv("DUNIT_PROOF") == Some("stack")
            && libdunit::getenv("MISSING") == None,
        0x84,
    );
    unsafe {
        check(
            (a as *const u64).sub(1).read() == 3
                && argv.add(3).read().is_null()
                && envp.add(1).read().is_null(),
            0x85,
        );
        let mut aux = (e + 16) as *const u64;
        let mut phdr = 0;
        let mut phent = 0;
        let mut phnum = 0;
        let mut entry = 0;
        let mut pagesz = 0;
        let mut secure = false;
        let mut end = false;
        for _ in 0..8 {
            let k = aux.read();
            let v = aux.add(1).read();
            aux = aux.add(2);
            match k {
                0 => {
                    check(v == 0, 0x86);
                    end = true;
                    break;
                }
                3 => phdr = v,
                4 => phent = v,
                5 => phnum = v,
                9 => entry = v,
                6 => pagesz = v,
                23 => secure = v == 0,
                // AT_RANDOM is deliberately absent in this *private no-libc*
                // probe: no actual entropy source is initialized yet.
                _ => libdunit::exit(0x87),
            }
        }
        check(
            end && secure
                && pagesz == 4096
                && entry == _start as *const () as u64
                && phent == 56
                && (1..=16).contains(&phnum)
                && (0x200000..0x210000).contains(&phdr)
                && phdr % 8 == 0,
            0x88,
        );
        let mut found_rx = false;
        for i in 0..phnum {
            let p = (phdr + phent * i) as *const u32;
            let ty = p.read();
            let flags = p.add(1).read();
            let start = (p.add(4) as *const u64).read();
            let size = (p.add(10) as *const u64).read();
            if ty == 1
                && flags & 1 != 0
                && flags & 2 == 0
                && start <= entry
                && start.checked_add(size).is_some_and(|end| entry < end)
            {
                found_rx = true;
            }
        }
        check(found_rx, 0x89);
    }
    libdunit::exit(43)
}
