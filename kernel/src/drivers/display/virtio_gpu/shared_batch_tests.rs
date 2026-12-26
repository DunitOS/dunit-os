use super::*;

struct Phase {
    ring: [u64; 1024],
    command: [u64; 512],
}
impl Phase {
    fn new() -> Self { Self { ring: [0; 1024], command: [0; 512] } }

    fn queue(&mut self, start: u16, count: usize) -> Virtq {
        Virtq {
            index: 0,
            layout: Layout::new(64).unwrap(),
            dma: DmaRegion { phys: 0, virt: self.ring.as_mut_ptr() as usize, pages: 2, published: true },
            notify_offset: 0,
            avail_idx: start.wrapping_add(count as u16),
            used_idx: start,
        }
    }

    fn complete(&mut self, start: u16, order: &[u32]) {
        let used = self.ring.as_mut_ptr() as usize + Layout::new(64).unwrap().used();
        unsafe {
            core::ptr::write_volatile((used + 2) as *mut u16,
                start.wrapping_add(order.len() as u16).to_le());
            for (i, &id) in order.iter().enumerate() {
                let slot = usize::from(start.wrapping_add(i as u16)) % 64;
                let entry = used + 4 + slot * 8;
                core::ptr::write_volatile(entry as *mut u32, id.to_le());
                core::ptr::write_volatile((entry + 4) as *mut u32, (RESPONSE_SIZE as u32).to_le());
            }
        }
        for i in 0..PresentRects::MAX {
            self.respond(i, header(VIRTIO_GPU_RESP_OK_NODATA, i));
        }
    }

    fn respond(&mut self, index: usize, hdr: CtrlHdr) {
        unsafe { core::ptr::write_volatile(
            (self.command.as_mut_ptr() as usize + index * STRIDE + RESPONSE_OFFSET) as *mut CtrlHdr,
            hdr,
        ); }
    }

    fn drain(&mut self, q: &mut Virtq, count: usize) -> Result<(), DisplayError> {
        let memory = q.layout.memory(q.dma.virt, 8192).unwrap();
        unsafe { q.drain_rect_phase(memory, self.command.as_mut_ptr() as usize, count) }
    }
}

#[test]
fn clipping_preserves_exact_independent_rectangles_and_fresh_full() {
    let source = [(1, 2, 5, 6), (9, 0, u32::MAX, 2), (u32::MAX, 0, 9, 1), (0, 8, 8, 0)];
    let plan = PresentRects::clip(&source, 10, 10, false).unwrap();
    let r = plan.as_slice();
    assert_eq!(r.len(), 2);
    assert_eq!((r[0].x, r[0].y, r[0].width, r[0].height), (1, 2, 5, 6));
    assert_eq!((r[1].x, r[1].y, r[1].width, r[1].height), (9, 0, 1, 2));
    assert!(plan.disjoint());
    let fresh = PresentRects::clip(&source, 10, 10, true).unwrap();
    let r = fresh.as_slice();
    assert_eq!(r.len(), 1);
    assert_eq!((r[0].x,r[0].y,r[0].width,r[0].height), (0,0,10,10));
    assert_eq!(PresentRects::clip(&[], 10, 10, false).unwrap().as_slice().len(), 1);
    assert!(PresentRects::clip(&[(0,0,0,0)], 10, 10, false).unwrap().as_slice().is_empty());
    assert!(PresentRects::clip(&[(0,0,1,1);17], 10, 10, false).is_err());
}

#[test]
fn only_disjoint_after_clipping_can_reorder() {
    assert!(!PresentRects::clip(&[(0,0,5,5),(4,4,10,10)], 8,8,false).unwrap().disjoint());
    assert!(PresentRects::clip(&[(0,0,5,5),(5,0,10,10)], 8,8,false).unwrap().disjoint());
    let r = PresentRects::clip(&[(8,7,9,9)], 10, 10, false).unwrap().rects[0];
    let x = transfer(r, 7, 10, header(VIRTIO_GPU_CMD_TRANSFER_TO_HOST_2D, 3));
    assert_eq!((x.offset, x.resource_id, x.hdr.fence_id), (312, 7, FIRST_FENCE + 3));
}

#[test]
fn every_head_may_complete_out_of_order_across_ring_wrap() {
    let mut device = Phase::new();
    let start = u16::MAX - 7;
    let mut queue = device.queue(start, PresentRects::MAX);
    let order: Vec<_> = (0..PresentRects::MAX as u32).rev().map(|x| x * 2).collect();
    device.complete(start, &order);
    assert_eq!(device.drain(&mut queue, PresentRects::MAX), Ok(()));
    assert_eq!(queue.used_idx, queue.avail_idx);
}

#[test]
fn invalid_heads_duplicates_and_excess_used_index_fail_closed() {
    for order in [[0,0], [1,2], [4,0], [64,2]] {
        let mut device = Phase::new();
        let mut queue = device.queue(0, 2);
        device.complete(0, &order);
        assert_eq!(device.drain(&mut queue, 2), Err(DisplayError::DeviceLost));
        assert_ne!(queue.used_idx, queue.avail_idx);
    }
    let mut device = Phase::new();
    let mut queue = device.queue(0, 2);
    device.complete(0, &[0,2,4]);
    assert_eq!(device.drain(&mut queue, 2), Err(DisplayError::DeviceLost));
    assert_eq!(queue.used_idx, 0);
}

#[test]
fn every_response_length_and_fence_must_match() {
    for length in [0u32, RESPONSE_SIZE as u32 - 1, RESPONSE_SIZE as u32 + 1] {
        let mut device = Phase::new();
        let mut queue = device.queue(0, 2);
        device.complete(0, &[2,0]);
        unsafe { core::ptr::write_volatile(
            (device.ring.as_mut_ptr() as usize + Layout::new(64).unwrap().used() + 8) as *mut u32,
            length.to_le(),
        ); }
        assert_eq!(device.drain(&mut queue, 2), Err(DisplayError::DeviceLost));
        assert_eq!(queue.used_idx, 0);
    }
    for bad in [
        CtrlHdr::new(VIRTIO_GPU_RESP_OK_NODATA),
        header(VIRTIO_GPU_RESP_OK_NODATA, 0),
        header(0x1200, 1),
        CtrlHdr { ctx_id: 7, ..header(VIRTIO_GPU_RESP_OK_NODATA, 1) },
        CtrlHdr { ring_idx: 1, ..header(VIRTIO_GPU_RESP_OK_NODATA, 1) },
        CtrlHdr { flags: 3, ..header(VIRTIO_GPU_RESP_OK_NODATA, 1) },
    ] {
        let mut device = Phase::new();
        let mut queue = device.queue(0, 2);
        device.complete(0, &[0,2]);
        device.respond(1, bad);
        assert_eq!(device.drain(&mut queue, 2), Err(DisplayError::DeviceLost));
        assert_eq!(queue.used_idx, 1);
    }
}
