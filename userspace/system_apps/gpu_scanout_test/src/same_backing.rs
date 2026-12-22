//! Opt-in QEMU fixture. Never write into a resource while it is active.
use super::{create_and_map_shared, fail, release_last_reader, require, wait_fence};

const WIDTH: u32 = 1920;
const HEIGHT: u32 = 1080;
const A: u32 = 0xff24_4466;
const B: u32 = 0xff28_6b3d;
const PATCH: u32 = 0xffdb_ac32;
const PATCH_RECT: [u32; 4] = [800, 400, 160, 100];
const CONTROL_RECT: [u32; 4] = [16, 16, 32, 24];

fn present(handle: u32, damage: &[[u32; 4]], token: u64) {
    let mut fence = 0;
    require(
        libdunit::display_present_shared(handle, WIDTH, HEIGHT, damage, Some(&mut fence)) == 0,
        "same-backing present",
    );
    require(fence > 0, "same-backing fence fd");
    wait_fence(fence, token);
}

fn capture(marker: &str, scancode: u8) {
    // The host waits for this fence-complete marker, takes the screenshot,
    // then sends the stage's unique key. No screenshot is sleep-timed.
    libdunit::println(marker);
    for _ in 0..3000 {
        if let Some(key) = libdunit::get_key_event() {
            if key.pressed && key.scancode == scancode && key.mods == 0 {
                return;
            }
        } else {
            libdunit::sleep_ms(10);
        }
    }
    fail("same-backing screenshot acknowledgement timeout");
}

pub(super) fn run() -> ! {
    let display = libdunit::handle_display_acquire();
    require(display > 0, "same-backing acquire display");
    let mut info = libdunit::FbInfo { addr: 0, width: 0, height: 0, pitch: 0 };
    require(libdunit::get_framebuffer(&mut info) && (info.width, info.height) == (WIDTH, HEIGHT),
            "same-backing 1920x1080 framebuffer");
    let pixels = WIDTH as usize * HEIGHT as usize;
    let bytes = pixels * 4;
    let (a, a_address) = create_and_map_shared(bytes);
    let (b, b_address) = create_and_map_shared(bytes);
    unsafe {
        core::slice::from_raw_parts_mut(a_address as *mut u32, pixels).fill(A);
        core::slice::from_raw_parts_mut(b_address as *mut u32, pixels).fill(B);
    }

    present(a, &[], 1);
    capture("[GPU-SAME-BACKING] A full fenced", 0x3f); // F5
    present(b, &[], 2);
    capture("[GPU-SAME-BACKING] B full fenced", 0x40); // F6
    // Both previous transfers and B's scanout selection have completed. A
    // remains attached but is no longer active. Change only A's future patch.
    unsafe {
        let pixels = core::slice::from_raw_parts_mut(a_address as *mut u32, pixels);
        let [x, y, w, h] = PATCH_RECT.map(|n| n as usize);
        for row in y..y + h {
            let start = row * WIDTH as usize + x;
            pixels[start..start + w].fill(PATCH);
        }
    }
    // QEMU should show the old host image of A: the control transfer does
    // not include the changed guest bytes. A is never written again.
    present(a, &[CONTROL_RECT], 3);
    capture("[GPU-SAME-BACKING] A control fenced", 0x41); // F7
    present(a, &[PATCH_RECT], 4);
    capture("[GPU-SAME-BACKING] A patch fenced", 0x42); // F8

    require(libdunit::shared_buffer::release(b, b_address, bytes) == 0, "release inactive B");
    release_last_reader(a, a_address, bytes, display as u32, true);
    libdunit::println("[GPU-SAME-BACKING] OK");
    libdunit::exit(0)
}
