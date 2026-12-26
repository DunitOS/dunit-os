#![no_std]
#![no_main]

use core::panic::PanicInfo;
use libdunit::wait_set::{self, Event, Interest, INFINITE, READ};

mod same_backing;
mod g3_recovery;

#[panic_handler]
fn panic(_: &PanicInfo) -> ! {
    fail("panic")
}

fn fail(reason: &str) -> ! {
    libdunit::print("[GPU-SCANOUT] FAIL ");
    libdunit::println(reason);
    libdunit::exit(1)
}

fn require(ok: bool, reason: &str) {
    if !ok {
        fail(reason);
    }
}

fn create_and_map_shared(bytes: usize) -> (u32, usize) {
    let h = libdunit::handle_create_shared(bytes);
    require(h > 0, "handle_create_shared");
    let handle = h as u32;
    let addr = libdunit::handle_map(handle, 0, bytes);
    require(addr > 0, "handle_map");
    (handle, addr as usize)
}

fn free_frame_bytes() -> u64 {
    let mut stats = libdunit::SystemStats::default();
    require(libdunit::get_system_stats(&mut stats) == 0, "get_system_stats");
    stats.pmm_free_bytes
}

fn wait_fence(fence_fd: u32, token: u64) {
    let interests = [Interest::descriptor(fence_fd, READ, token)];
    let mut events = [Event::default(); 1];
    match wait_set::wait(&interests, &mut events, INFINITE) {
        Ok(1) => {
            require(
                events[0].token == token && (events[0].events & READ) != 0,
                "fence wait event",
            );
        }
        _ => fail("wait_set fence wait"),
    }
    require(libdunit::close(fence_fd as usize) == 0, "close fence_fd");
}

fn release_last_reader(handle: u32, address: usize, bytes: usize, display: u32, gpu: bool) {
    let before_release = free_frame_bytes();
    require(libdunit::shared_buffer::release(handle, address, bytes) == 0, "release active slot");
    let before_close = free_frame_bytes();
    require(libdunit::handle_close(display) == 0, "close display lease");
    if gpu {
        let backing_bytes = (bytes.div_ceil(4096) * 4096) as u64;
        require(before_close.saturating_sub(before_release) < backing_bytes, "backing freed while scanned out");
        require(free_frame_bytes().saturating_sub(before_close) >= backing_bytes, "scanout never freed");
        libdunit::println("[GPU-SCANOUT] last DMA reader retained and released backing OK");
    }
}

#[no_mangle]
pub extern "C" fn _start(argc: usize, argv: *const *const u8, envp: *const *const u8) -> ! {
    libdunit::init_runtime(argc, argv, envp);
    if libdunit::arg(1) == Some("g3-recovery") {
        require(argc == 2, "G3 recovery arguments");
        g3_recovery::run(true);
    }
    if libdunit::arg(1) == Some("g3-default") {
        require(argc == 2, "G3 default arguments");
        g3_recovery::run(false);
    }
    if libdunit::arg(1) == Some("same-backing") {
        require(argc == 2, "same-backing arguments");
        same_backing::run();
    }

    let disp = libdunit::handle_display_acquire();
    require(disp > 0, "handle_display_acquire");
    let disp_handle = disp as u32;

    let mut fb = libdunit::FbInfo {
        addr: 0,
        width: 0,
        height: 0,
        pitch: 0,
    };
    require(libdunit::get_framebuffer(&mut fb), "get_framebuffer");
    require(fb.width >= 64 && fb.height >= 64, "framebuffer dimensions");

    // Validation checks on both GPU and fallback backends.
    let bad_cursor = [0u32; 4];
    let rc_oversize = libdunit::display_set_cursor(&bad_cursor, 65, 65, 0, 0);
    require(
        rc_oversize == libdunit::EINVAL || rc_oversize == libdunit::EOPNOTSUPP,
        "oversized cursor rejection",
    );
    let rc_bad_handle = libdunit::display_present_shared(999_999, fb.width, fb.height, &[], None);
    require(
        rc_bad_handle == libdunit::EBADF || rc_bad_handle == libdunit::EINVAL,
        "invalid shared handle rejection",
    );
    libdunit::println("[GPU-SCANOUT] validation OK");

    // Probe cursorq hardware cursor (16x16 ARGB).
    let mut cursor_pixels = [0u32; 16 * 16];
    for y in 0..16 {
        for x in 0..16 {
            cursor_pixels[y * 16 + x] = if x == 0 || y == 0 { 0xffff_ffff } else { 0xff11_2233 };
        }
    }
    let cursor_rc = libdunit::display_set_cursor(&cursor_pixels, 16, 16, 1, 1);
    let gpu_expected = match cursor_rc {
        0 => {
            require(libdunit::display_move_cursor(96, 80, true) == 0, "move_cursor show");
            require(libdunit::display_move_cursor(120, 100, false) == 0, "move_cursor hide");
            libdunit::println("[GPU-SCANOUT] hw_cursor OK");
            true
        }
        e if e == libdunit::EOPNOTSUPP => {
            require(
                libdunit::display_move_cursor(10, 10, true) == libdunit::EOPNOTSUPP,
                "move_cursor fallback",
            );
            libdunit::println("[GPU-SCANOUT] hw_cursor fallback EOPNOTSUPP OK");
            false
        }
        _ => fail("display_set_cursor"),
    };

    // Double-buffered SharedFrames zero-copy page flip + dirty rect + WaitSet fence.
    let pixels = (fb.width as usize).saturating_mul(fb.height as usize);
    let bytes = pixels.saturating_mul(4);
    let (h_a, addr_a) = create_and_map_shared(bytes);
    let (h_b, addr_b) = create_and_map_shared(bytes);

    unsafe {
        let slice_a = core::slice::from_raw_parts_mut(addr_a as *mut u32, pixels);
        slice_a.fill(0xff10_2030);
        let slice_b = core::slice::from_raw_parts_mut(addr_b as *mut u32, pixels);
        slice_b.fill(0xff20_4060);
    }

    let source = unsafe { core::slice::from_raw_parts(addr_a as *const u8, bytes) };
    require(libdunit::fb_present(source, fb.width, fb.height, 0, 0) == 0, "fb_present");
    libdunit::println("[GPU-SCANOUT] full frame copy OK");

    let mut fence_a = 0u32;
    let present_a = libdunit::display_present_shared(
        h_a,
        fb.width,
        fb.height,
        &[[0, 0, fb.width, fb.height]],
        Some(&mut fence_a),
    );
    if gpu_expected {
        require(present_a == 0, "present_shared A");
        require(fence_a > 0, "fence A fd");
        wait_fence(fence_a, 0xA1);

        let mut fence_b = 0u32;
        let present_b = libdunit::display_present_shared(
            h_b,
            fb.width,
            fb.height,
            &[[16, 16, 48, 48]],
            Some(&mut fence_b),
        );
        require(present_b == 0, "present_shared B flip");
        require(fence_b > 0, "fence B fd");
        wait_fence(fence_b, 0xB2);

        require(
            libdunit::display_present_shared(h_a, fb.width, fb.height, &[[0, 0, 32, 32]], None)
                == 0,
            "present_shared A flip back",
        );
        libdunit::println("[GPU-SCANOUT] shared_flip OK");

        // With A and B resident, two more distinct buffers force eviction.
        // Release each userspace mapping while the driver's pin is still live.
        for _ in 0..2 {
            let (handle, address) = create_and_map_shared(bytes);
            require(
                libdunit::display_present_shared(handle, fb.width, fb.height, &[], None) == 0,
                "present additional shared slot",
            );
            require(libdunit::shared_buffer::release(handle, address, bytes) == 0, "release slot");
        }
        require(
            libdunit::display_present_shared(h_b, fb.width, fb.height, &[], None) == 0,
            "reattach evicted slot B",
        );
        libdunit::println("[GPU-SCANOUT] eviction and reattach OK");
    } else {
        require(present_a == libdunit::EOPNOTSUPP, "present_shared fallback");
        libdunit::println("[GPU-SCANOUT] shared_flip fallback EOPNOTSUPP OK");
    }

    require(libdunit::shared_buffer::release(h_a, addr_a, bytes) == 0, "release A");
    release_last_reader(h_b, addr_b, bytes, disp_handle, gpu_expected);

    libdunit::println("[GPU-SCANOUT] OK");
    libdunit::exit(0)
}
