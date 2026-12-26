//! Private VirGL controlq transport. Only the fixed, bounded operations below
//! are reachable from display master. Guest callers cannot supply commands,
//! resource/context IDs, physical addresses, shader text, or a scanout target.
use super::*;

pub(super) const FEATURE: u32 = 1; // VIRTIO_GPU_F_VIRGL
const CTX: u32 = 1; // private context namespace; never concurrent
const FMT: u32 = VIRTIO_GPU_FORMAT_B8G8R8A8_UNORM;
const HDR: usize = core::mem::size_of::<CtrlHdr>();
const CTX_CREATE: u32 = 0x0200;
const CTX_DESTROY: u32 = 0x0201;
const CTX_ATTACH: u32 = 0x0202;
const CTX_DETACH: u32 = 0x0203;
const CREATE_3D: u32 = 0x0204;
const WRITE_3D: u32 = 0x0205;
const READ_3D: u32 = 0x0206;
const SUBMIT_3D: u32 = 0x0207;
const DETACH_BACKING: u32 = 0x0107;
const OK: u32 = VIRTIO_GPU_RESP_OK_NODATA;

struct Target {
    id: u32,
    dma: DmaRegion,
    attached: bool,
    backed: bool,
}

impl VirtioGpu {
    /// Build a packet in the private control page, never from untrusted wire
    /// bytes. Each synchronous completion must echo our fence AND context.
    fn g3_command(
        &mut self,
        command: u32,
        ctx: u32,
        fixed: &[u32],
        stream: &[u32],
        response: u32,
        capacity: usize,
    ) -> Result<(usize, usize), DisplayError> {
        self.ensure_queues_idle()?;
        let words = fixed
            .len()
            .checked_add(stream.len())
            .ok_or(DisplayError::InvalidMode)?;
        if words > (4096 - HDR) / 4 || !(HDR..=4096).contains(&capacity) {
            return Err(DisplayError::InvalidMode);
        }
        let size = HDR + words * 4;
        if ((size + 15) & !15) + capacity > 4096 {
            return Err(DisplayError::InvalidMode);
        }
        // The baseline VirGL fence callback has a 32-bit ticket. Never wrap.
        self.g3_ticket = self
            .g3_ticket
            .checked_add(1)
            .ok_or(DisplayError::Unavailable)?;
        let ticket = u64::from(self.g3_ticket);
        let hdr = CtrlHdr {
            flags: VIRTIO_GPU_FLAG_FENCE,
            ctx_id: ctx,
            fence_id: ticket,
            ..CtrlHdr::new(command)
        };
        let request = self.cmd_dma.virt;
        unsafe {
            core::ptr::write_volatile(request as *mut CtrlHdr, hdr);
            let dst = (request + HDR) as *mut u32;
            core::ptr::copy_nonoverlapping(fixed.as_ptr(), dst, fixed.len());
            core::ptr::copy_nonoverlapping(stream.as_ptr(), dst.add(fixed.len()), stream.len());
        }
        let (addr, len) = self.control_exchange(size, capacity)?;
        let reply = unsafe { core::ptr::read_volatile(addr as *const CtrlHdr) };
        if (reply.flags & VIRTIO_GPU_FLAG_FENCE) == 0
            || reply.fence_id != ticket
            || reply.ctx_id != ctx
        {
            self.quarantine();
            return Err(DisplayError::DeviceLost);
        }
        if reply.cmd_type != response {
            return Err(DisplayError::Io);
        }
        Ok((addr + HDR, len - HDR))
    }

    pub(super) fn detect_g3(&mut self, num_capsets: u32) -> Option<u32> {
        // Only VirGL2 reports the actual maximum 2D texture extent. Do not
        // infer it from the framebuffer or invent one for legacy hosts.
        for index in 0..num_capsets.min(32) {
            let (info, n) = self
                .g3_command(0x108, 0, &[index, 0], &[], 0x1102, HDR + 16)
                .ok()?;
            if n != 16 {
                return None;
            }
            let read = |p: usize| unsafe { core::ptr::read_volatile(p as *const u32) };
            if read(info) != 2 || read(info + 4) < 2 {
                continue;
            }
            let n = read(info + 8) as usize;
            // virgl_hw.h: offsets in the stable virgl_caps_v2 wire prefix.
            const SAMPLER_MASK: usize = 4;
            const GLSL_LEVEL: usize = 264;
            const RENDER_MASK: usize = 68;
            const MAX_RT: usize = 280;
            const MAX_TEXTURE: usize = 484;
            if !(MAX_TEXTURE + 4..=4000).contains(&n) {
                return None;
            }
            let (caps, got) = self
                .g3_command(0x109, 0, &[2, 2], &[], 0x1103, HDR + n)
                .ok()?;
            if got != n
                || read(caps) < 2
                || read(caps + RENDER_MASK) & (1 << FMT) == 0
                || read(caps + MAX_RT) == 0
            {
                return None;
            }
            self.g3_shader_caps =
                read(caps + SAMPLER_MASK) & (1 << FMT) != 0 && read(caps + GLSL_LEVEL) >= 130;
            return Some(read(caps + MAX_TEXTURE)).filter(|&v| v >= 1);
        }
        None
    }

    pub(in super::super) fn g3_reset_acknowledged(&self) -> bool {
        self.can_restore_2d
            && self.failed
            && self.reset_confirmed
            && self.common.read_u8(COMMON_DEVICE_STATUS) == 0
    }

    /// Recover publication after retiring an acknowledged G3 DMA generation.
    /// A certified VGA aperture is independent of the failing VirGL renderer;
    /// prefer it to submitting more GL-backed commands after device reset.
    /// Without that strict proof, retain the original one-shot 2D attempt.
    pub(in super::super) fn g3_recover_display(&mut self) -> Result<Framebuffer, DisplayError> {
        if !self.g3_reset_acknowledged() || !self.shared_slots.is_empty() {
            return Err(DisplayError::DeviceLost);
        }
        #[cfg(feature = "private-g3-virgl")]
        if let Some(vga) = self.legacy_candidate.as_ref().filter(|v| v.matches(self.cur_w, self.cur_h)) {
            // No re-enable/retry after an attempted independent fallback.
            self.can_restore_2d = false;
            self.g3_extent = None;
            self.g3_shader_caps = false;
            self.g3_canary_passed = false;
            vga.activate()?;
            if self.common.read_u8(COMMON_DEVICE_STATUS) != 0 {
                return Err(DisplayError::DeviceLost);
            }
            let fb = vga.framebuffer();
            self.legacy_framebuffer = Some(fb);
            self.cursor_available = false;
            self.cursor_visible = false;
            crate::serial_write("[G3-RECOVERY] legacy VGA scanout restored; reset ACK, PCI DMA disabled; fixed geometry\r\n");
            return Ok(fb);
        }
        self.g3_recover_2d()?;
        Ok(self.current_framebuffer())
    }

    /// May only follow an observed reset and retirement of the old SharedFrame
    /// pins. Reuse the published framebuffer mapping/geometry, never memory
    /// from a non-acknowledged DMA generation. One attempt per device lifetime.
    pub(in super::super) fn g3_recover_2d(&mut self) -> Result<(), DisplayError> {
        if !self.g3_reset_acknowledged() || !self.shared_slots.is_empty() {
            return Err(DisplayError::DeviceLost);
        }
        let had_cursor = self.cursor_resource_id != 0;
        self.can_restore_2d = false;
        self.g3_extent = None;
        self.g3_shader_caps = false;
        self.g3_canary_passed = false;
        self.reset_confirmed = false;
        self.failed = false;
        let result = (|| {
            self.common
                .write_u8(COMMON_DEVICE_STATUS, STATUS_ACKNOWLEDGE);
            self.common
                .write_u8(COMMON_DEVICE_STATUS, STATUS_ACKNOWLEDGE | STATUS_DRIVER);
            if !accept_features(&self.common, 0) {
                return Err(DisplayError::DeviceLost);
            }
            for q in &mut self.queues {
                // Upon acknowledged device reset all descriptors, used indices
                // and host resources from the previous generation are invalid.
                unsafe { core::ptr::write_bytes(q.dma.virt as *mut u8, 0, q.dma.pages * 4096) };
                q.avail_idx = 0;
                q.used_idx = 0;
                configure_queue(&self.common, &self.notify, self.notify_multiplier, q)
                    .ok_or(DisplayError::DeviceLost)?;
            }
            self.common.write_u8(
                COMMON_DEVICE_STATUS,
                STATUS_ACKNOWLEDGE | STATUS_DRIVER | STATUS_FEATURES_OK | STATUS_DRIVER_OK,
            );
            self.kernel_resource_id = 1;
            self.active_resource_id = 1;
            self.next_resource_id = 2;
            self.cursor_resource_id = 0;
            self.activate_scanout(1, self.cur_w, self.cur_h)?;
            self.submit_fenced(&CmdResourceFlush {
                hdr: CtrlHdr::fenced(VIRTIO_GPU_CMD_RESOURCE_FLUSH),
                r: GpuRect {
                    x: 0,
                    y: 0,
                    width: self.cur_w,
                    height: self.cur_h,
                },
                resource_id: 1,
                padding: 0,
            })?;
            if had_cursor {
                let restored = (|| {
                    self.ensure_cursor_resource()?;
                    self.upload_cursor()?;
                    self.submit_cursor_cmd(&CmdUpdateCursor {
                        hdr: CtrlHdr::new(VIRTIO_GPU_CMD_UPDATE_CURSOR),
                        pos: self.cursor_pos,
                        resource_id: if self.cursor_visible {
                            self.cursor_resource_id
                        } else {
                            0
                        },
                        hot_x: self.cursor_hot_x,
                        hot_y: self.cursor_hot_y,
                        padding: 0,
                    })
                })();
                if let Err(error) = restored {
                    if self.failed {
                        return Err(error);
                    }
                    // A terminal cursor rejection is not loss of confirmed
                    // scanout. Clients can immediately use a software cursor.
                    self.cursor_available = false;
                    self.cursor_resource_id = 0;
                    self.cursor_visible = false;
                }
            }
            Ok(())
        })();
        if result.is_err() {
            self.quarantine();
            return Err(DisplayError::DeviceLost);
        }
        crate::serial_write(
            "[VIRTIO-GPU] 2D scanout restored after acknowledged reset; G3 disabled\r\n",
        );
        Ok(())
    }

    pub(in super::super) fn g3_limits(&self) -> Option<(u32, u32)> {
        if self.failed {
            None
        } else {
            self.g3_extent.map(|x| (x, x))
        }
    }

    fn op(&mut self, command: u32, ctx: u32, words: &[u32]) -> Result<(), DisplayError> {
        self.g3_command(command, ctx, words, &[], OK, HDR)
            .map(|_| ())
    }

    fn submit_stream(&mut self, words: &[u32]) -> Result<(), DisplayError> {
        let n = words
            .len()
            .checked_mul(4)
            .and_then(|v| u32::try_from(v).ok())
            .ok_or(DisplayError::InvalidMode)?;
        self.g3_command(SUBMIT_3D, CTX, &[n, 0], words, OK, HDR)
            .map(|_| ())
    }

    fn with_context<T>(
        &mut self,
        f: impl FnOnce(&mut Self) -> Result<T, DisplayError>,
    ) -> Result<T, DisplayError> {
        // Legacy context_init=0 creates VirGL without negotiating context-init.
        // nlen=4 followed by context_init and a 64-byte zero-padded debug name.
        let mut create = [0u32; 18];
        create[0] = 4;
        create[2] = u32::from_le_bytes(*b"dunt");
        self.op(CTX_CREATE, CTX, &create)?;
        let result = f(self);
        if self.failed || self.op(CTX_DESTROY, CTX, &[]).is_err() {
            self.quarantine();
            return Err(DisplayError::DeviceLost);
        }
        result
    }

    fn with_target<T>(
        &mut self,
        w: u32,
        h: u32,
        bind: u32,
        f: impl FnOnce(&mut Self, &Target) -> Result<T, DisplayError>,
    ) -> Result<T, DisplayError> {
        let bytes = w
            .checked_mul(h)
            .and_then(|x| x.checked_mul(4))
            .ok_or(DisplayError::InvalidMode)?;
        let dma = DmaRegion::allocate((bytes as usize).div_ceil(4096))
            .ok_or(DisplayError::Unavailable)?;
        let id = self.next_resource_id;
        self.next_resource_id = id.checked_add(1).ok_or(DisplayError::Unavailable)?;
        if id <= 1
            || id == self.active_resource_id
            || id == self.kernel_resource_id
            || id == self.cursor_resource_id
        {
            return Err(DisplayError::Unavailable);
        }
        self.op(CREATE_3D, 0, &[id, 2, FMT, bind, w, h, 1, 1, 0, 0, 0, 0])?;
        let mut t = Target {
            id,
            dma,
            attached: false,
            backed: false,
        };
        let result = (|| {
            // From before publication until terminal fenced teardown (or an
            // acknowledged reset), no Drop can return these pages to the PMM.
            t.dma.publish();
            let pa = t.dma.phys as u64;
            self.op(
                VIRTIO_GPU_CMD_RESOURCE_ATTACH_BACKING,
                0,
                &[id, 1, pa as u32, (pa >> 32) as u32, bytes, 0],
            )?;
            t.backed = true;
            self.op(CTX_ATTACH, CTX, &[id, 0])?;
            t.attached = true;
            f(self, &t)
        })();
        if self.failed
            || (t.attached && self.op(CTX_DETACH, CTX, &[id, 0]).is_err())
            || (t.backed && self.op(DETACH_BACKING, 0, &[id, 0]).is_err())
            || self.op(VIRTIO_GPU_CMD_RESOURCE_UNREF, 0, &[id, 0]).is_err()
        {
            self.quarantine();
            if self.reset_confirmed {
                t.dma.published = false;
            }
            return Err(DisplayError::DeviceLost);
        }
        t.dma.published = false;
        result
    }

    fn transfer_3d(&mut self, op: u32, id: u32, w: u32, h: u32) -> Result<(), DisplayError> {
        // virtio_gpu_transfer_host_3d: box, byte offset, id, level, row/layer pitch.
        self.op(op, CTX, &[0, 0, 0, w, h, 1, 0, 0, id, 0, w * 4, 0])
    }

    pub(in super::super) fn g3_canary(
        &mut self,
        w: u32,
        h: u32,
        color: u32,
    ) -> Result<(), DisplayError> {
        let (mw, mh) = self.g3_limits().ok_or(if self.failed {
            DisplayError::DeviceLost
        } else {
            DisplayError::Unsupported
        })?;
        if w == 0 || h == 0 || w > 64 || h > 64 || w > mw || h > mh {
            return Err(DisplayError::InvalidMode);
        }
        let expected = 0xff00_0000 | (color & 0x00ff_ffff);
        let result = self.with_context(|gpu| {
            gpu.with_target(w, h, 2, |gpu, t| {
                let pixels = t.dma.virt as *mut u32;
                // Distinct from requested output even for black/transparent input.
                for i in 0..(w * h) as usize {
                    unsafe {
                        core::ptr::write_volatile(pixels.add(i), !expected);
                    }
                }
                gpu.transfer_3d(WRITE_3D, t.id, w, h)?;
                gpu.submit_stream(&clear_stream(t.id, expected))?;
                gpu.transfer_3d(READ_3D, t.id, w, h)?;
                for i in 0..(w * h) as usize {
                    if unsafe { core::ptr::read_volatile(pixels.add(i)) } != expected {
                        return Err(DisplayError::Io);
                    }
                }
                Ok(())
            })
        });
        self.g3_canary_passed = result.is_ok();
        // A terminal rejection or wrong pixels disables G3, not working 2D.
        if matches!(result, Err(DisplayError::Io | DisplayError::DeviceLost)) {
            self.g3_extent = None;
        }
        result
    }
    pub(in super::super) fn g3_glass_limits(&self) -> Option<(u32, u32)> {
        if self.g3_shader_caps && self.g3_canary_passed {
            self.g3_limits().map(|(w, h)| (w.min(127), h.min(127)))
        } else {
            None
        }
    }

    /// Synchronously shade a private tile. No user/DMA mappings are aliased;
    /// commit the output only after full transfer, readback and fenced teardown.
    pub(in super::super) fn g3_glass(
        &mut self,
        w: u32,
        h: u32,
        params: [u32; 4],
        source: &[u32],
        dest: &mut [u32],
    ) -> Result<(), DisplayError> {
        let (mw, mh) = self.g3_glass_limits().ok_or(if self.failed {
            DisplayError::DeviceLost
        } else {
            DisplayError::Unsupported
        })?;
        let n = (w as usize)
            .checked_mul(h as usize)
            .ok_or(DisplayError::InvalidMode)?;
        if w == 0
            || h == 0
            || w > mw
            || h > mh
            || source.len() != n
            || dest.len() != n
            || params[0] > 64
            || params[1] > 8
            || params[2] > 16
        {
            return Err(DisplayError::InvalidMode);
        }
        // A failed teardown cannot publish partial output. This is kernel
        // staging (not DMA), bounded to 127*127 pixels.
        let mut completed = alloc::vec::Vec::new();
        completed
            .try_reserve_exact(n)
            .map_err(|_| DisplayError::Unavailable)?;
        let result = self.with_context(|gpu| {
            gpu.with_target(w, h, 1 << 3, |gpu, src| {
                let p = src.dma.virt as *mut u32;
                for (i, &v) in source.iter().enumerate() {
                    unsafe {
                        core::ptr::write_volatile(p.add(i), v | 0xff00_0000);
                    }
                }
                gpu.transfer_3d(WRITE_3D, src.id, w, h)?;
                gpu.with_target(w, h, 2, |gpu, dst| {
                    // transfer reports OK even for some rejected Gallium operations;
                    // poison the backing and clear the host target to alpha=0.
                    // The fixed shader writes alpha=1 to every destination pixel.
                    let p = dst.dma.virt as *mut u32;
                    for i in 0..n {
                        unsafe {
                            core::ptr::write_volatile(p.add(i), 0);
                        }
                    }
                    gpu.transfer_3d(WRITE_3D, dst.id, w, h)?;
                    let mut stream = alloc::vec::Vec::new();
                    stream
                        .try_reserve_exact(1008)
                        .map_err(|_| DisplayError::Unavailable)?;
                    stream.resize(1008, 0);
                    let len = super::g3_shader::encode(&mut stream, src.id, dst.id, w, h, params)?;
                    gpu.submit_stream(&stream[..len])?;
                    gpu.transfer_3d(READ_3D, dst.id, w, h)?;
                    for i in 0..n {
                        let value = unsafe { core::ptr::read_volatile(p.add(i)) };
                        if value >> 24 != 255 {
                            return Err(DisplayError::Io);
                        }
                        completed.push(value);
                    }
                    Ok(())
                })
            })
        });
        if matches!(result, Err(DisplayError::Io | DisplayError::DeviceLost)) {
            self.g3_shader_caps = false;
        }
        result?;
        // A private qualification kernel can exercise the exact real reset,
        // queue recreation and pin retirement after a live desktop draw. No
        // userspace parameter enables this path in a normal build.
        #[cfg(feature = "g3-reset-fixture")]
        // active_resource_id can only be the kernel scanout or a live shared
        // scanout (switch_shared_scanout updates it after a fenced switch).
        if self.active_resource_id != self.kernel_resource_id
            && !self.shared_slots.is_empty()
            && self.cursor_visible
            && self.cursor_resource_id != 0
        {
            crate::serial_write("[G3-TEST] injecting device reset after fenced desktop tile\r\n");
            self.quarantine();
            return Err(DisplayError::DeviceLost);
        }
        dest.copy_from_slice(&completed);
        Ok(())
    }
}

// Encode n/255 as correctly rounded IEEE-754 binary32 without ever touching
// the kernel FPU state (including non-primary canary colours).
fn unorm(n: u32) -> u32 {
    if n == 0 {
        return 0;
    }
    if n == 255 {
        return 0x3f80_0000;
    }
    let exponent = 31 - n.leading_zeros() as i32 - 8;
    let significand = ((u64::from(n) << (23 - exponent)) + 127) / 255;
    (((127 + exponent) as u32) << 23) + (significand as u32 - (1 << 23))
}

fn clear_stream(rid: u32, color: u32) -> [u32; 19] {
    [
        1 | (8 << 8) | (5 << 16),
        1,
        rid,
        FMT,
        0,
        0, // CREATE_OBJECT surface
        5 | (3 << 16),
        1,
        0,
        1, // SET_FRAMEBUFFER_STATE
        7 | (8 << 16),
        4, // CLEAR COLOR0
        unorm((color >> 16) & 255),
        unorm((color >> 8) & 255),
        unorm(color & 255),
        0x3f80_0000,
        0,
        0,
        0,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_unorm_for_every_byte() {
        for x in 0..=255 {
            assert_eq!(unorm(x), ((x as f32) / 255.0).to_bits());
        }
    }

    #[test]
    fn bounded_clear_packet_consumes_exactly_one_target_and_opaque_rgba() {
        let w = clear_stream(19, 0xff38_79ca);
        assert_eq!(&w[0..6], &[0x50801, 1, 19, FMT, 0, 0]);
        assert_eq!(&w[6..10], &[0x30005, 1, 0, 1]);
        assert_eq!(&w[10..12], &[0x80007, 4]);
        assert_eq!(
            &w[12..16],
            &[unorm(0x38), unorm(0x79), unorm(0xca), unorm(255)]
        );
        assert_eq!(&w[16..], &[0, 0, 0]);
    }
}
