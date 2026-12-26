//! Bounded two-phase publication for independent shared scanout rectangles.
//! Preserve every rectangle and every device fence; reduce doorbells and
//! synchronous queue round trips, not the amount of required pixel work.
use super::*;
use crate::virtio_split_ring::Memory;

pub(super) struct PresentRects {
    rects: [GpuRect; Self::MAX],
    count: usize,
}

impl PresentRects {
    // Existing DisplayPresentShared ABI admits at most 16 rectangles.
    pub(super) const MAX: usize = 16;

    pub(super) fn clip(
        rects: &[(u32, u32, u32, u32)],
        width: u32,
        height: u32,
        fresh: bool,
    ) -> Result<Self, DisplayError> {
        if rects.len() > Self::MAX {
            return Err(DisplayError::InvalidMode);
        }
        let mut result = Self { rects: [GpuRect::default(); Self::MAX], count: 0 };
        let full = [(0, 0, width, height)];
        for &(x, y, w, h) in if fresh || rects.is_empty() { &full[..] } else { rects } {
            let x = x.min(width);
            let y = y.min(height);
            let w = w.min(width - x);
            let h = h.min(height - y);
            if w != 0 && h != 0 {
                result.rects[result.count] = GpuRect { x, y, width: w, height: h };
                result.count += 1;
            }
        }
        Ok(result)
    }

    pub(super) fn as_slice(&self) -> &[GpuRect] { &self.rects[..self.count] }

    pub(super) fn disjoint(&self) -> bool {
        // Clipping guarantees all edge additions fit. Touching edges are
        // independent; overlapping rectangles retain the old paired order.
        let rects = self.as_slice();
        rects.iter().enumerate().all(|(i, a)| rects[..i].iter().all(|b| {
            a.x + a.width <= b.x || b.x + b.width <= a.x ||
                a.y + a.height <= b.y || b.y + b.height <= a.y
        }))
    }
}

const STRIDE: usize = 128;
const RESPONSE_OFFSET: usize = 64;
const RESPONSE_SIZE: usize = core::mem::size_of::<CtrlHdr>();
const FIRST_FENCE: u64 = CONTROL_FENCE_ID + 1;
const _: () = assert!(PresentRects::MAX * STRIDE <= 4096);
const _: () = assert!(core::mem::size_of::<CmdTransferToHost2d>() <= RESPONSE_OFFSET);
const _: () = assert!(core::mem::size_of::<CmdResourceFlush>() <= RESPONSE_OFFSET);
const _: () = assert!(RESPONSE_OFFSET + RESPONSE_SIZE <= STRIDE);
const _: () = assert!(RESPONSE_OFFSET % core::mem::align_of::<CtrlHdr>() == 0);

fn header(command: u32, index: usize) -> CtrlHdr {
    CtrlHdr { fence_id: FIRST_FENCE + index as u64, ..CtrlHdr::fenced(command) }
}

fn transfer(r: GpuRect, resource_id: u32, width: u32, hdr: CtrlHdr) -> CmdTransferToHost2d {
    CmdTransferToHost2d {
        hdr, r, offset: (u64::from(r.y) * u64::from(width) + u64::from(r.x)) * 4,
        resource_id, padding: 0,
    }
}

fn flush(r: GpuRect, resource_id: u32, hdr: CtrlHdr) -> CmdResourceFlush {
    CmdResourceFlush { hdr, r, resource_id, padding: 0 }
}

impl VirtioGpu {
    pub(super) fn present_rects(
        &mut self,
        resource_id: u32,
        regions: &PresentRects,
    ) -> Result<(), DisplayError> {
        // Overlaps retain transfer/flush order. The private VirGL timeline
        // remains serialized until independently qualified for concurrent
        // fences. The normal 2D queue need not advertise IN_ORDER.
        let max_batch = if regions.disjoint() && !self.can_restore_2d {
            (self.queues[0].layout.size() / 2).min(PresentRects::MAX)
        } else { 1 };
        let width = self.cur_w;
        for chunk in regions.as_slice().chunks(max_batch.max(1)) {
            if let [r] = chunk {
                self.submit_fenced(&transfer(*r, resource_id, width,
                    CtrlHdr::fenced(VIRTIO_GPU_CMD_TRANSFER_TO_HOST_2D)))?;
                self.submit_fenced(&flush(*r, resource_id,
                    CtrlHdr::fenced(VIRTIO_GPU_CMD_RESOURCE_FLUSH)))?;
            } else {
                // Transfers may finish out of order. Every transfer fence
                // must be validated before any corresponding flush begins.
                self.submit_rect_phase(chunk, |r, i| transfer(r, resource_id, width,
                    header(VIRTIO_GPU_CMD_TRANSFER_TO_HOST_2D, i)))?;
                self.submit_rect_phase(chunk, |r, i| flush(r, resource_id,
                    header(VIRTIO_GPU_CMD_RESOURCE_FLUSH, i)))?;
            }
        }
        Ok(())
    }

    fn submit_rect_phase<Req: Copy>(
        &mut self,
        rects: &[GpuRect],
        request: impl Fn(GpuRect, usize) -> Req,
    ) -> Result<(), DisplayError> {
        // Check both queues before touching shared command DMA. Scratch is
        // exclusively kernel-owned and every chain gets distinct request and
        // response spans. No caller-supplied descriptor or fence is accepted.
        self.ensure_queues_idle()?;
        let req_size = core::mem::size_of::<Req>();
        let count = rects.len();
        if count == 0 || count > PresentRects::MAX || count * 2 > self.queues[0].layout.size()
            || req_size > RESPONSE_OFFSET
        {
            return Err(DisplayError::InvalidMode);
        }
        let result = unsafe {
            let q = &mut self.queues[0];
            q.submit_rect_phase(&self.notify, self.cmd_dma.virt, self.cmd_dma.phys,
                rects, request)
        };
        if result.is_err() { self.quarantine(); }
        result
    }
}

impl Virtq {
    unsafe fn submit_rect_phase<Req: Copy>(
        &mut self,
        notify: &MmioSlice,
        cmd_virt: usize,
        cmd_phys: usize,
        rects: &[GpuRect],
        request: impl Fn(GpuRect, usize) -> Req,
    ) -> Result<(), DisplayError> {
        let bytes = self.dma.pages.checked_mul(4096).ok_or(DisplayError::DeviceLost)?;
        let ring = self.layout.memory(self.dma.virt, bytes).ok_or(DisplayError::DeviceLost)?;
        if self.avail_idx != self.used_idx || ring.used_index() != self.used_idx {
            return Err(DisplayError::DeviceLost);
        }
        let req_size = core::mem::size_of::<Req>();
        // Prepare the entire phase before publishing any descriptor head.
        for (i, &rect) in rects.iter().enumerate() {
            let slot = i * STRIDE;
            let head = i * 2;
            core::ptr::write_volatile((cmd_virt + slot) as *mut Req, request(rect, i));
            core::ptr::write_bytes((cmd_virt + slot + RESPONSE_OFFSET) as *mut u8, 0, RESPONSE_SIZE);
            write_desc(self.desc_virt(), head, (cmd_phys + slot) as u64, req_size as u32,
                VRING_DESC_F_NEXT, (head + 1) as u16);
            write_desc(self.desc_virt(), head + 1, (cmd_phys + slot + RESPONSE_OFFSET) as u64,
                RESPONSE_SIZE as u32, VRING_DESC_F_WRITE, 0);
        }
        for i in 0..rects.len() {
            ring.publish(&mut self.avail_idx, self.used_idx, (i * 2) as u16)
                .map_err(|_| DisplayError::DeviceLost)?;
        }
        before_notify();
        notify.write_u16(self.notify_offset, self.index);
        self.drain_rect_phase(ring, cmd_virt, rects.len())
    }

    /// The device can return any outstanding head in any order. Never read a
    /// response until the used element has published its exact expected length.
    unsafe fn drain_rect_phase(
        &mut self,
        ring: Memory,
        cmd_virt: usize,
        count: usize,
    ) -> Result<(), DisplayError> {
        let mut pending = (1u32 << count) - 1;
        for remaining in (1..=count).rev() {
            let mut spins = 0;
            while ring.used_index() == self.used_idx && spins < TIMEOUT_SPINS {
                core::hint::spin_loop();
                spins += 1;
            }
            let entry = ring.completion(self.used_idx, remaining)
                .map_err(|_| DisplayError::DeviceLost)?
                .ok_or(DisplayError::DeviceLost)?;
            let index = (entry.id / 2) as usize;
            if entry.id % 2 != 0 || index >= count || pending & (1 << index) == 0
                || entry.length as usize != RESPONSE_SIZE
            {
                return Err(DisplayError::DeviceLost);
            }
            let resp = core::ptr::read_volatile((cmd_virt + index * STRIDE + RESPONSE_OFFSET)
                as *const CtrlHdr);
            if resp.cmd_type != VIRTIO_GPU_RESP_OK_NODATA
                || resp.flags != VIRTIO_GPU_FLAG_FENCE
                || resp.fence_id != FIRST_FENCE + index as u64
                || resp.ctx_id != 0 || resp.ring_idx != 0
            {
                return Err(DisplayError::DeviceLost);
            }
            pending &= !(1 << index);
            self.used_idx = self.used_idx.wrapping_add(1);
        }
        if pending != 0 || self.used_idx != self.avail_idx || ring.used_index() != self.used_idx {
            return Err(DisplayError::DeviceLost);
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "shared_batch_tests.rs"]
mod tests;
