//! DMA ownership and scanout for client shared frames.
use super::*;

#[cfg(test)]
#[path = "shared_tests.rs"]
mod tests;

#[derive(Clone, Copy)]
pub(super) struct SharedSlot {
    resource_id: u32,
    shared_id: u64,
    width: u32,
    height: u32,
}

impl VirtioGpu {
    pub(in super::super) fn release_shared_slots(&mut self) -> alloc::vec::Vec<u64> {
        let mut retired = alloc::vec::Vec::new();
        while !self.failed && !self.shared_slots.is_empty() {
            match self.retire_oldest_shared_slot() {
                Ok(id) => retired.push(id),
                Err(_) => break,
            }
        }
        if self.reset_confirmed {
            retired.extend(self.shared_slots.drain(..).map(|slot| slot.shared_id));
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
        let slot = self.shared_slots[0];
        if self.active_resource_id == slot.resource_id {
            self.switch_shared_scanout(self.kernel_resource_id)?;
        }
        self.unref_resource(slot.resource_id)?;
        Ok(self.shared_slots.remove(0).shared_id)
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
        if self.failed {
            return Err(DisplayError::DeviceLost);
        }
        if width != self.cur_w || height != self.cur_h {
            return Err(DisplayError::InvalidMode);
        }
        let needed_bytes = (width as usize)
            .checked_mul(height as usize)
            .and_then(|px| px.checked_mul(4))
            .ok_or(DisplayError::InvalidMode)?;
        if pages.len() * 4096 < needed_bytes {
            return Err(DisplayError::InvalidMode);
        }

        let res_id = if let Some(pos) = self
            .shared_slots
            .iter()
            .position(|s| s.shared_id == shared_id && s.width == width && s.height == height)
        {
            let slot = self.shared_slots.remove(pos);
            self.shared_slots.push(slot);
            slot.resource_id
        } else {
            if self.shared_slots.len() >= MAX_SHARED_SLOTS {
                pins.retired.push(self.retire_oldest_shared_slot()?);
            }
            let rid = self.next_resource_id;
            self.next_resource_id = self.next_resource_id.wrapping_add(1).max(1);
            let create = CmdResourceCreate2d {
                hdr: CtrlHdr::fenced(VIRTIO_GPU_CMD_RESOURCE_CREATE_2D),
                resource_id: rid,
                format: VIRTIO_GPU_FORMAT_B8G8R8X8_UNORM,
                width,
                height,
            };
            self.submit_fenced(&create)?;
            self.shared_slots.push(SharedSlot {
                resource_id: rid,
                shared_id,
                width,
                height,
            });
            pins.retained = true;
            if let Err(error) = self.submit_attach_backing_pages(rid, pages, needed_bytes) {
                if error == DisplayError::DeviceLost {
                    self.quarantine();
                } else {
                    // The attach was rejected before publication or returned a
                    // validated error response. Retire the resource explicitly.
                    self.unref_resource(rid)?;
                    self.shared_slots.pop();
                    pins.retained = false;
                }
                return Err(error);
            }
            rid
        };

        self.switch_shared_scanout(res_id)?;

        let default_full = [(0u32, 0u32, self.cur_w, self.cur_h)];
        let slice = if rects.is_empty() { &default_full[..] } else { rects };
        for &(rx, ry, rw, rh) in slice {
            let cx = rx.min(self.cur_w);
            let cy = ry.min(self.cur_h);
            let cw = rw.min(self.cur_w.saturating_sub(cx));
            let ch = rh.min(self.cur_h.saturating_sub(cy));
            if cw == 0 || ch == 0 {
                continue;
            }
            let r = GpuRect {
                x: cx,
                y: cy,
                width: cw,
                height: ch,
            };
            let offset = ((cy as u64) * (self.cur_w as u64) + (cx as u64)) * 4;
            let transfer = CmdTransferToHost2d {
                hdr: CtrlHdr::fenced(VIRTIO_GPU_CMD_TRANSFER_TO_HOST_2D),
                r,
                offset,
                resource_id: res_id,
                padding: 0,
            };
            self.submit_fenced(&transfer)?;
            let flush = CmdResourceFlush {
                hdr: CtrlHdr::fenced(VIRTIO_GPU_CMD_RESOURCE_FLUSH),
                r,
                resource_id: res_id,
                padding: 0,
            };
            self.submit_fenced(&flush)?;
        }

        self.fence_seq = self.fence_seq.saturating_add(1);
        Ok(self.fence_seq)
    }

    fn submit_attach_backing_pages(
        &mut self,
        resource_id: u32,
        pages: &[PhysicalAddress],
        mut remaining: usize,
    ) -> Result<(), DisplayError> {
        let mut entries: usize = 0;
        let max_entries = (BACKING_DMA_PAGES * 4096) / core::mem::size_of::<MemEntry>();
        let dst = self.backing_dma.virt as *mut MemEntry;
        let mut run_addr: Option<u64> = None;
        let mut run_len: u32 = 0;

        for &phys in pages {
            if remaining == 0 {
                break;
            }
            let chunk = remaining.min(4096) as u32;
            remaining -= chunk as usize;
            let addr = phys.as_usize() as u64;
            match run_addr {
                Some(base) if base + run_len as u64 == addr && run_len.checked_add(chunk).is_some() => {
                    run_len += chunk;
                }
                Some(base) => {
                    if entries >= max_entries {
                        return Err(DisplayError::InvalidMode);
                    }
                    unsafe {
                        core::ptr::write_volatile(
                            dst.add(entries),
                            MemEntry {
                                addr: base,
                                length: run_len,
                                padding: 0,
                            },
                        );
                    }
                    entries += 1;
                    run_addr = Some(addr);
                    run_len = chunk;
                }
                None => {
                    run_addr = Some(addr);
                    run_len = chunk;
                }
            }
        }
        if let Some(base) = run_addr {
            if entries >= max_entries {
                return Err(DisplayError::InvalidMode);
            }
            unsafe {
                core::ptr::write_volatile(
                    dst.add(entries),
                    MemEntry {
                        addr: base,
                        length: run_len,
                        padding: 0,
                    },
                );
            }
            entries += 1;
        }
        if entries == 0 {
            return Err(DisplayError::InvalidMode);
        }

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

            let avail = q.avail_virt();
            let ring_slot = (q.avail_idx as usize) % q.size;
            core::ptr::write_volatile((avail + 4 + ring_slot * 2) as *mut u16, 0);
            q.avail_idx = q.avail_idx.wrapping_add(1);
            fence(Ordering::Release);
            core::ptr::write_volatile((avail + 2) as *mut u16, q.avail_idx);
            fence(Ordering::SeqCst);
            self.notify.write_u16(q.notify_offset, q.index);

            let used = q.used_virt();
            let mut spins = 0usize;
            while core::ptr::read_volatile((used + 2) as *const u16) == q.used_idx
                && spins < TIMEOUT_SPINS
            {
                core::hint::spin_loop();
                spins += 1;
            }
            if core::ptr::read_volatile((used + 2) as *const u16) == q.used_idx {
                return Err(DisplayError::DeviceLost);
            }
            fence(Ordering::Acquire);
            let elem_addr = used + 4 + ((q.used_idx as usize) % q.size) * 8;
            let used_id = core::ptr::read_volatile(elem_addr as *const u32);
            if core::ptr::read_volatile((used + 2) as *const u16) != q.used_idx.wrapping_add(1)
                || used_id != 0
            {
                return Err(DisplayError::DeviceLost);
            }
            q.used_idx = q.used_idx.wrapping_add(1);
            let resp = core::ptr::read_volatile((self.cmd_dma.virt + resp_offset) as *const CtrlHdr);
            if resp.flags & VIRTIO_GPU_FLAG_FENCE == 0 || resp.fence_id != CONTROL_FENCE_ID {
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
