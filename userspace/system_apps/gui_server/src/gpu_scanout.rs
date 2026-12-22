//! VirtIO-GPU hardware cursor, SharedFrames zero-copy backbuffer, and fullscreen
//! direct-scanout promotion with automatic software fallback on bochs-vbe/Limine.
use alloc::vec::Vec;
use gui_protocol_v1::wire::FORMAT_XRGB8888;

use crate::gpu_scanout_damage as damage;

struct SharedBack {
    handle: u32,
    ptr: *mut u32,
    bytes: usize,
    pixels: usize,
}

impl Drop for SharedBack {
    fn drop(&mut self) {
        libdunit::shared_buffer::release(self.handle, self.ptr as usize, self.bytes);
    }
}

pub(super) struct Scanout {
    shared_back: Option<SharedBack>,
    hw_present_active: bool,
    hw_cursor_probed: bool,
    hw_cursor_active: bool,
    cursor_colors: [u32; 2],
    last_cursor: Option<(i32, i32, bool)>,
    direct_active: bool,
    direct_logged: bool,
    direct_last: Option<(u32, u32, u64)>,
}

impl Scanout {
    pub fn new(bw: usize, bh: usize, fill: u32, software_only: bool) -> Self {
        let pixels = bw.saturating_mul(bh);
        let bytes = pixels.saturating_mul(4);
        let mut shared_back = None;
        let mut hw_present_active = false;
        if !software_only && bytes > 0 {
            let h = libdunit::handle_create_shared(bytes);
            if h > 0 {
                let handle = h as u32;
                let mapped = libdunit::handle_map(handle, 0, bytes);
                if mapped > 0 {
                    let ptr = mapped as *mut u32;
                    let slice = unsafe { core::slice::from_raw_parts_mut(ptr, pixels) };
                    slice.fill(fill);
                    // Probe once cleanly; EOPNOTSUPP on bochs-vbe falls back immediately.
                    if libdunit::display_present_shared(handle, bw as u32, bh as u32, &[], None)
                        == 0
                    {
                        libdunit::println("[GUI] virtio-gpu shared_scanout enabled (zero-copy)");
                        hw_present_active = true;
                        shared_back = Some(SharedBack {
                            handle,
                            ptr,
                            bytes,
                            pixels,
                        });
                    } else {
                        libdunit::shared_buffer::release(handle, mapped as usize, bytes);
                    }
                } else {
                    libdunit::handle_close(handle);
                }
            }
        }
        Self {
            shared_back,
            hw_present_active,
            hw_cursor_probed: software_only,
            hw_cursor_active: false,
            cursor_colors: [0, 0],
            last_cursor: None,
            direct_active: false,
            direct_logged: false,
            direct_last: None,
        }
    }

    pub fn shared_back_handle(&self) -> Option<u32> {
        self.shared_back.as_ref().map(|b| b.handle)
    }

    pub fn back_mut<'a>(&'a mut self, fallback: &'a mut Vec<u32>) -> &'a mut [u32] {
        if let Some(ref mut sb) = self.shared_back {
            unsafe { core::slice::from_raw_parts_mut(sb.ptr, sb.pixels) }
        } else {
            fallback.as_mut_slice()
        }
    }

    pub fn hw_cursor_active(&self) -> bool {
        self.hw_cursor_active
    }

    pub fn sync_cursor(&mut self, cursor: &crate::cursor::Cursor, colors: [u32; 2]) {
        if self.hw_cursor_probed && (!self.hw_cursor_active || self.cursor_colors == colors) {
            return;
        }
        self.hw_cursor_probed = true;
        let (argb, cw, ch) = crate::cursor::to_argb_bounded(cursor, colors);
        if cw == 0 || ch == 0 {
            return;
        }
        if libdunit::display_set_cursor(&argb, cw, ch, 0, 0) == 0 {
            if !self.hw_cursor_active {
                libdunit::println("[GUI] hw_cursor enabled (cursorq)");
            }
            self.hw_cursor_active = true;
            self.cursor_colors = colors;
        } else {
            self.hw_cursor_active = false;
        }
    }

    /// True only when the hardware cursor submission was accepted.
    pub fn move_cursor(&mut self, x: i32, y: i32, visible: bool) -> bool {
        if !self.hw_cursor_active {
            return false;
        }
        let state = (x, y, visible);
        if self.last_cursor == Some(state) {
            return false;
        }
        if libdunit::display_move_cursor(x, y, visible) == 0 {
            self.last_cursor = Some(state);
            true
        } else {
            self.hw_cursor_active = false;
            false
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn try_direct_scanout(
        &mut self,
        bw: usize,
        bh: usize,
        blocked: bool,
        overlay_open: bool,
        wins: &[crate::Win],
        z: &[usize],
        workspace: usize,
        clients: &[crate::ClientState],
        window_effects: &crate::window_effects::Effects,
        now: u64,
        theme: &crate::Theme,
        effects: &crate::Effects,
        duration: u32,
        damage_cache: &mut crate::damage_runtime::Cache,
        performance: &mut crate::performance::Profiler,
    ) -> bool {
        if !self.hw_present_active || blocked || overlay_open {
            self.exit_direct(damage_cache);
            return false;
        }
        let top = z
            .iter()
            .rev()
            .copied()
            .find(|&wi| {
                let w = &wins[wi];
                w.alive && !w.minimized && w.ws == workspace
            });
        let Some(wi) = top else {
            self.exit_direct(damage_cache);
            return false;
        };
        let w = &wins[wi];
        let (v, _, _) = window_effects.visual(w, now, theme, effects);
        let alpha = (crate::animation::progress(now, w.born, duration, false)
            * window_effects.alpha(w.pid, now)
            / 255
            * w.opacity as u32
            / 255) as i32;
        if w.motion.is_some()
            || w.format != FORMAT_XRGB8888
            || alpha != 255
            || v.cx != 0
            || v.cy != 0
            || v.sw != bw as i32
            || v.sh != bh as i32
            || v.border != 0
            || v.title_h != 0
        {
            self.exit_direct(damage_cache);
            return false;
        }
        let Some(client) = clients.iter().find(|c| c.pid == w.pid) else {
            self.exit_direct(damage_cache);
            return false;
        };
        let Some((handle, frame)) = client.buffers.active_shared() else {
            self.exit_direct(damage_cache);
            return false;
        };
        if frame.width != bw as u32
            || frame.height != bh as u32
            || frame.stride != (bw * 4) as u32
            || frame.offset != 0
            || frame.format != FORMAT_XRGB8888
        {
            self.exit_direct(damage_cache);
            return false;
        }

        let key = (w.pid, handle, frame.commit);
        if self.direct_active && self.direct_last == Some(key) && client.dirty.is_none() {
            return true;
        }

        let dirty = client.dirty.map(|r| (r.x, r.y, r.w, r.h));
        let rects = damage::transfer_rect(
            self.direct_active, self.direct_last, key, dirty, bw as u32, bh as u32,
        );
        let slice = rects.as_ref().map_or(&[][..], core::slice::from_ref);
        let start = performance.stamp();
        let result = libdunit::display_present_shared(handle, bw as u32, bh as u32, slice, None);
        if performance.collecting() {
            let pixels = if slice.is_empty() {
                bw as u64 * bh as u64
            } else {
                slice.iter().map(|rect| u64::from(rect[2]) * u64::from(rect[3])).sum()
            };
            performance.present(start, pixels, result == 0);
            if result == 0 {
                use crate::scanout_diagnostics::Backing;
                // Same criterion as the existing dirty-transfer policy; never
                // expose a client PID, protocol token or compositor handle.
                let backing = if damage::can_apply(self.direct_active, self.direct_last, key) {
                    Backing::Same
                } else if self.direct_active && self.direct_last.is_some() {
                    Backing::Replaced
                } else {
                    Backing::Initial
                };
                performance.scanout_present(rects, bw as u32, bh as u32, backing);
            }
        }
        if result == 0 {
            self.direct_active = true;
            self.direct_last = Some(key);
            if !self.direct_logged {
                libdunit::println("[GUI] direct_scanout promoted");
                self.direct_logged = true;
            }
            true
        } else {
            self.exit_direct(damage_cache);
            false
        }
    }

    fn exit_direct(&mut self, damage_cache: &mut crate::damage_runtime::Cache) {
        if self.direct_active {
            self.direct_active = false;
            self.direct_last = None;
            damage_cache.invalidate();
        }
    }
}
