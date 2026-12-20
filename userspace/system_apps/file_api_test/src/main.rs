#![no_std]
#![no_main]

use core::panic::PanicInfo;

const PATH: &str = "/tmp/file_api_test.txt";

#[panic_handler]
fn panic(_: &PanicInfo) -> ! {
    loop {
        unsafe {
            core::arch::asm!("pause", options(nomem, nostack));
        }
    }
}

#[no_mangle]
pub extern "C" fn _start() -> ! {
    libdunit::println("file_api_test: start");

    if let Err(code) = libdunit::write_string(PATH, "alpha\n") {
        fail("write_string", code);
    }
    if let Err(code) = libdunit::append_string(PATH, "beta\n") {
        fail("append_string", code);
    }
    if !libdunit::file_exists(PATH) {
        libdunit::println("file_api_test: file_exists failed");
        libdunit::exit(3);
    }

    match libdunit::read_to_string(PATH) {
        Ok(contents) => {
            if contents.as_bytes() != b"alpha\nbeta\n" {
                libdunit::println("file_api_test: data mismatch");
                libdunit::exit(4);
            }
        }
        Err(code) => fail("read_to_string", code),
    }

    bounded_assets();
    if libdunit::unlink(PATH) != 0 {
        fail("cleanup", libdunit::EIO);
    }
    libdunit::println("file_api_test: OK");
    libdunit::exit(0);
}

fn bounded_assets() {
    const DATA: &str = "/tmp/file_api_test-bounded.bin";
    const EMPTY: &str = "/tmp/file_api_test-empty.bin";
    const MISSING: &str = "/tmp/file_api_test-missing.bin";
    let before = open_handles();
    // Cross both the native copy cap and the internal 4 KiB read chunks.
    let payload = [b'a'; 4096];
    let fd = libdunit::open(DATA, libdunit::OPEN_WRITE | libdunit::OPEN_CREATE | libdunit::OPEN_TRUNC);
    if fd < 0 {
        fail("bounded fixture open", fd);
    }
    let fd = fd as usize;
    for _ in 0..17 {
        let written = libdunit::write(fd, &payload);
        if written != payload.len() as isize {
            fail("bounded fixture write", if written < 0 { written } else { libdunit::EIO });
        }
    }
    let closed = libdunit::close(fd);
    if closed < 0 {
        fail("bounded fixture close", closed);
    }
    let len = 17 * payload.len();
    match libdunit::read_binary_checked(DATA, len) {
        Ok(data) if data.len() == len && data.iter().all(|&byte| byte == b'a') => {}
        Ok(_) => fail("bounded exact contents", libdunit::EIO),
        Err(code) => fail("bounded exact read", code),
    }
    if libdunit::read_binary_checked(DATA, len - 1) != Err(libdunit::EFBIG)
        || libdunit::read_binary(DATA, len - 1).is_some()
    {
        fail("bounded oversized or optional prefix", libdunit::EIO);
    }
    if libdunit::read_binary_checked(MISSING, 10) != Err(libdunit::ENOENT) {
        fail("bounded missing file", libdunit::EIO);
    }
    libdunit::write_string(EMPTY, "").unwrap_or_else(|code| fail("empty fixture", code));
    match libdunit::read_binary_checked(EMPTY, 0) {
        Ok(data) if data.is_empty() => {}
        Ok(_) => fail("bounded empty data", libdunit::EIO),
        Err(code) => fail("bounded empty fixture", code),
    }
    libdunit::write_string(EMPTY, "a").unwrap_or_else(|code| fail("nonempty fixture", code));
    if libdunit::read_binary_checked(EMPTY, 0) != Err(libdunit::EFBIG) {
        fail("bounded zero budget", libdunit::EIO);
    }
    for path in [EMPTY, DATA] {
        let result = libdunit::unlink(path);
        if result < 0 {
            fail("bounded fixture cleanup", result);
        }
    }
    if open_handles() != before {
        fail("bounded leaked handle", libdunit::EIO);
    }
    libdunit::println("file_api_test: bounded exact limit errors cleanup OK");
}

fn open_handles() -> u64 {
    let mut stats = libdunit::SystemStats::default();
    let result = libdunit::get_system_stats(&mut stats);
    if result < 0 {
        fail("bounded fixture stats", result);
    }
    stats.fs_open_handles
}

fn fail(op: &str, code: isize) -> ! {
    libdunit::print("file_api_test: ");
    libdunit::print(op);
    libdunit::print(" failed ");
    libdunit::println(libdunit::error_name(code));
    libdunit::exit(1);
}
