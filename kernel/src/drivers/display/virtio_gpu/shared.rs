//! DMA ownership and scanout for client shared frames.
use super::*;
use super::shared_batch::PresentRects;

#[cfg(test)]
#[path = "shared_tests.rs"]
mod tests;

impl VirtioGpu {
    pub(in super::super) fn release_shared_slots(&mut self) -> RetiredPins {
        let mut retired = RetiredPins::default();
        while !self.failed && !self.shared_slots.is_empty() {
            match self.retire_oldest_shared_slot() {
                Ok(id) => retired.push(id),
                Err(_) => break,
            }
        }
        if self.reset_confirmed {
            while !self.shared_slots.is_empty() {
                retired.push(self.shared_slots.retire_oldest());
            }
        }
        retired
    }

    fn switch_shared_scanout(&mut self, resource_id: u32) -> Result<(), DisplayError> {
        if self.active_resource_id != resource_id {
            self.submit_fenced(&CmdSetScanout {
                hdr: CtrlHdr::fenced(VIRTIO_GPU_CMD_SET_SCANOUT),
                r: GpuRect { x: 0, y: 0, width: self.cur_w, height: self.cur_h },
                scanout_id: 0,
                resource_id,
            })?;
            self.active_resource_id = resource_id;
        }
        Ok(())
    }

    fn retire_oldest_shared_slot(&mut self) -> Result<u64, DisplayError> {
        let slot = self.shared_slots.oldest().ok_or(DisplayError::Unavailable)?;
        if self.active_resource_id == slot.resource_id {
            self.switch_shared_scanout(self.kernel_resource_id)?;
        }
        self.unref_resource(slot.resource_id)?;
        Ok(self.shared_slots.retire_oldest())
    }

    /// The slot takes ownership before backing can become visible to the device.
    pub(in super::super) fn present_shared(
        &mut self,
        shared_id: u64,
        pages: &[PhysicalAddress],
        width: u32,
        height: u32,
        rects: &[(u32, u32, u32, u32)],
        pins: &mut SharedPins,
    ) -> Result<u64, DisplayError> {
        if self.legacy_framebuffer.is_some() { return Err(DisplayError::Unsupported); }
        if self.failed {
            return Err(DisplayError::DeviceLost);
        }
        if width != self.cur_w || height != self.cur_h {
            return Err(DisplayError::InvalidMode);
        }
        if rects.len() > PresentRects::MAX {
            return Err(DisplayError::InvalidMode);
        }
        let needed_bytes = xrgb_bytes(width, height, pages.len())?;
        // Reserve before changing any device state. Publish only after every
        // transfer and flush fence has completed, including on cache hits.
        let sequence = self.fence_seq.checked_add(1).ok_or(DisplayError::Unavailable)?;
        let cached = self.shared_slots.promote(shared_id, width, height);
        let regions = PresentRects::clip(rects, width, height, cached.is_none())?;
        let res_id = if let Some(id) = cached {
            id
        } else {
            // Validate and stage the entire mapping before evicting any pin.
            // UNREF, SET_SCANOUT and CREATE use cmd_dma, never backing_dma.
            self.ensure_queues_idle()?;
            let dst = self.backing_dma.virt as *mut MemEntry;
            let capacity = self.backing_dma.pages * 4096 / core::mem::size_of::<MemEntry>();
            let entries = dma_runs(pages, needed_bytes, capacity, |index, addr, length| {
                // dma_runs bounds each index by the allocated scratch extent.
                unsafe {
                    core::ptr::write_volatile(dst.add(index), MemEntry { addr, length, padding: 0 });
                }
            })?;
            let rid = allocate_id(&mut self.next_resource_id)?;
            if self.shared_slots.is_full() {
                pins.retired.push(self.retire_oldest_shared_slot()?);
            }
            let create = CmdResourceCreate2d {
                hdr: CtrlHdr::fenced(VIRTIO_GPU_CMD_RESOURCE_CREATE_2D),
                resource_id: rid,
                format: VIRTIO_GPU_FORMAT_B8G8R8X8_UNORM,
                width,
                height,
            };
            self.submit_fenced(&create)?;
            self.shared_slots.attach(SharedSlot {
                resource_id: rid,
                shared_id,
                width,
                height,
            });
            pins.retained = true;
            if let Err(error) = self.submit_attach_backing_pages(rid, entries) {
                if error == DisplayError::DeviceLost {
                    self.quarantine();
                } else {
                    // The attach was rejected before publication or returned a
                    // validated error response. Retire the resource explicitly.
                    self.unref_resource(rid)?;
                    self.shared_slots.cancel_attach();
                    pins.retained = false;
                }
                return Err(error);
            }
            rid
        };

        self.switch_shared_scanout(res_id)?;

        self.present_rects(res_id, &regions)?;
        self.fence_seq = sequence;
        Ok(sequence)
    }

    fn submit_attach_backing_pages(
        &mut self,
        resource_id: u32,
        entries: usize,
    ) -> Result<(), DisplayError> {
        self.ensure_queues_idle()?;
        let req = CmdAttachHdr {
            hdr: CtrlHdr::fenced(VIRTIO_GPU_CMD_RESOURCE_ATTACH_BACKING),
            resource_id,
            nr_entries: entries as u32,
        };
        let req_size = core::mem::size_of::<CmdAttachHdr>();
        let entries_bytes = entries * core::mem::size_of::<MemEntry>();
        let resp_offset = 64usize;
        let resp_size = core::mem::size_of::<CtrlHdr>();

        unsafe {
            core::ptr::write_volatile(self.cmd_dma.virt as *mut CmdAttachHdr, req);
            core::ptr::write_bytes((self.cmd_dma.virt + resp_offset) as *mut u8, 0, resp_size);

            let q = &mut self.queues[0];
            write_desc(q.desc_virt(), 0, self.cmd_dma.phys as u64, req_size as u32, VRING_DESC_F_NEXT, 1);
            write_desc(q.desc_virt(), 1, self.backing_dma.phys as u64, entries_bytes as u32, VRING_DESC_F_NEXT, 2);
            write_desc(
                q.desc_virt(),
                2,
                (self.cmd_dma.phys + resp_offset) as u64,
                resp_size as u32,
                VRING_DESC_F_WRITE,
                0,
            );

            if q.submit_and_wait(&self.notify) != Ok(resp_size) {
                self.quarantine();
                return Err(DisplayError::DeviceLost);
            }
            let resp = core::ptr::read_volatile((self.cmd_dma.virt + resp_offset) as *const CtrlHdr);
            if resp.flags & VIRTIO_GPU_FLAG_FENCE == 0 || resp.fence_id != CONTROL_FENCE_ID {
                self.quarantine();
                return Err(DisplayError::DeviceLost);
            }
            if resp.cmd_type == VIRTIO_GPU_RESP_OK_NODATA {
                Ok(())
            } else {
                Err(DisplayError::Io)
            }
        }
    }
}
