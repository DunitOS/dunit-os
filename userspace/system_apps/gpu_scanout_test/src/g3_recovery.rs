//! Private native reset evidence using the actual display master and shared
//! framebuffer/cursor operations. No production service or ABI additions.
extern crate alloc;
use alloc::{vec, vec::Vec};
use super::{create_and_map_shared, fail, free_frame_bytes, require, wait_fence};
use libdunit::{display_gpu, EACCES, EIO, EOPNOTSUPP};

const BASE: u32 = 0xff18_4266;
const PATCH: u32 = 0xffe0_a62d;
const PATCH_RECT: [u32; 4] = [32, 24, 80, 56];

fn framebuffer() -> libdunit::FbInfo {
    let mut fb = libdunit::FbInfo { addr: 0, width: 0, height: 0, pitch: 0 };
    require(libdunit::get_framebuffer(&mut fb) && fb.width >= 128 && fb.height >= 128
        && fb.width <= 1920 && fb.height <= 1080 && fb.pitch == fb.width * 4,
        "G3 framebuffer geometry");
    fb
}

fn tile() -> Vec<u32> {
    let mut tile = vec![0; 48 * 48];
    for (i,p) in tile.iter_mut().enumerate() {
        let x = i % 48;
        let y = i / 48;
        *p = 0xff000000 | (((x*19+y*13)as u32&255)<<16) |
             (((x*7+y*11)as u32&255)<<8) | ((x^y)as u32&255);
    }
    tile
}

fn capture() {
    libdunit::println("[G3-RECOVERY-PROBE] CPU full frame and patch ready");
    for _ in 0..3000 {
        if let Some(key) = libdunit::get_key_event() {
            if key.pressed && key.scancode == 0x42 && key.mods == 0 { return; } // F8
        } else { libdunit::sleep_ms(10); }
    }
    fail("G3 screenshot acknowledgement timeout")
}

pub(super) fn run(reset: bool) -> ! {
    require(display_gpu::query() == Err(EACCES), "G3 pre-lease query");
    let handle = libdunit::handle_display_acquire();
    require(handle > 0, "G3 acquire display");
    let fb = framebuffer();
    let bytes = fb.width as usize * fb.height as usize * 4;
    let pixels = bytes / 4;
    if reset {
        require(display_gpu::query().is_ok(), "G3 capability");
        require(display_gpu::canary(16, 16, 0x00d35127) == 0, "G3 fenced canary");
        require(display_gpu::glass_query().is_ok(), "G3 shader capability");
        let source = tile();
        let mut composed = source.clone();
        require(display_gpu::glass(48,48,9,2,8,0x33b8d5fa,&mut composed)==0,
                "G3 genuine pre-reset shader");
        require([0,47,47*48,48*48-1].iter().all(|&i| composed[i]==source[i])
                && composed[23*48+24]!=source[23*48+24], "G3 shader pixel oracle");
        libdunit::println("[G3-RECOVERY-PROBE] GPU canary and shader readback verified");
    } else {
        require(display_gpu::query() == Err(EOPNOTSUPP), "default must not negotiate G3");
        require(display_gpu::glass_query() == Err(EOPNOTSUPP), "default shader unsupported");
        libdunit::println("[G3-RECOVERY-PROBE] default GPU capability absent");
    }
    let (shared, address) = create_and_map_shared(bytes);
    unsafe { core::slice::from_raw_parts_mut(address as *mut u32, pixels).fill(0xff304b28); }
    if reset {
        let mut old_fence = 0;
        require(libdunit::display_present_shared(shared, fb.width, fb.height, &[], Some(&mut old_fence)) == 0
                && old_fence > 0, "G3 live shared scanout");
        let cursor = [0xffeeddccu32; 16*16];
        require(libdunit::display_set_cursor(&cursor,16,16,0,0)==0
                && libdunit::display_move_cursor(96,80,true)==0, "G3 live cursorq");
        libdunit::println("[G3-RECOVERY-PROBE] active fenced shared scanout and cursor");
        let mut discarded = tile();
        let original = discarded.clone();
        require(display_gpu::glass(48,48,9,2,8,0x33b8d5fa,&mut discarded)==EIO
                && discarded==original, "G3 injected loss must not return pixels/success");
        let recovered = framebuffer();
        require((recovered.width,recovered.height,recovered.pitch)==(fb.width,fb.height,fb.pitch),
                "G3 recovered geometry");
        require(display_gpu::query()==Err(EOPNOTSUPP), "G3 disabled after loss");
        let mut rejected_fence = 0;
        require(libdunit::display_present_shared(shared,fb.width,fb.height,&[],Some(&mut rejected_fence))==EOPNOTSUPP
                && rejected_fence==0, "G3 no new DMA scanout/fence after independent fallback");
        require(libdunit::display_move_cursor(100,80,true)==EOPNOTSUPP
                && libdunit::display_set_cursor(&cursor,16,16,0,0)==EOPNOTSUPP, "G3 retired cursorq");
        // This is a successfully completed old fence, not fabricated fence
        // success for the failed shader or rejected new shared present.
        wait_fence(old_fence, 7);
        libdunit::println("[G3-RECOVERY-PROBE] old fence valid; new GPU/cursor disabled");
    }
    // CPU writes only after the backend has published verified new backing.
    // The test's user SharedFrames mapping is now an ordinary CPU source.
    unsafe { core::slice::from_raw_parts_mut(address as *mut u32, pixels).fill(BASE); }
    let full = unsafe { core::slice::from_raw_parts(address as *const u8, bytes) };
    require(libdunit::fb_present(full,fb.width,fb.height,0,0)==0, "G3 full CPU present");
    let patch = vec![PATCH; 80*56];
    let patch_bytes = unsafe { core::slice::from_raw_parts(patch.as_ptr() as *const u8, patch.len()*4) };
    let [x,y,w,h]=PATCH_RECT;
    require(libdunit::fb_present(patch_bytes,w,h,x,y)==0, "G3 CPU patch present");
    if reset { capture(); }
    let before=free_frame_bytes();
    require(libdunit::shared_buffer::release(shared,address,bytes)==0, "G3 release user backing");
    if reset {
        require(free_frame_bytes().saturating_sub(before) >= (bytes.div_ceil(4096)*4096) as u64,
                "G3 old device pin retained after acknowledged reset");
        libdunit::println("[G3-RECOVERY-PROBE] old DMA-backed frames retired while lease remains held");
    }
    require(libdunit::handle_close(handle as u32)==0, "G3 close display lease");
    libdunit::println("[G3-RECOVERY-PROBE] PASS");
    libdunit::exit(0)
}
