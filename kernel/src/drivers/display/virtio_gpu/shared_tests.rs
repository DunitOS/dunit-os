use super::*;

struct FakeDevice {
    registers: [u64; 8],
    ring: [u64; 1024],
    command: [u64; 512],
    backing: [u64; 2],
}

impl FakeDevice {
    fn new() -> Self {
        Self { registers: [0; 8], ring: [0; 1024], command: [0; 512], backing: [0; 2] }
    }

    fn driver(&mut self) -> VirtioGpu {
        let ring = self.ring.as_mut_ptr() as usize;
        let command = self.command.as_mut_ptr() as usize;
        let registers = self.registers.as_mut_ptr() as usize;
        let dma = |virt: usize| DmaRegion { phys: 0, virt, pages: 0, published: true };
        let mmio = || MmioSlice { base: registers, length: 64, published: true };
        let queue = |index| Virtq {
            index,
            layout: Layout::new(4).unwrap(),
            dma: DmaRegion { pages: 2, ..dma(ring) },
            notify_offset: 0,
            avail_idx: 0,
            used_idx: 0,
        };
        VirtioGpu {
            common: mmio(),
            notify: mmio(),
            _isr: None,
            queues: [queue(0), queue(1)],
            cmd_dma: dma(command),
            fb_dma: dma(0),
            cursor_dma: dma(0),
            backing_dma: dma(self.backing.as_mut_ptr() as usize),
            g3_extent: None,
            g3_ticket: 1,
            g3_shader_caps: false,
            g3_canary_passed: false,
            can_restore_2d: false,
            #[cfg(feature = "private-g3-virgl")]
            legacy_candidate: None,
            legacy_framebuffer: None,
            notify_multiplier: 0,
            cursor_pos: CursorPos::default(),
            cursor_visible: false,
            cursor_available: true,
            budget_px: 1,
            cur_w: 1,
            cur_h: 1,
            preferred: None,
            max_w: 1,
            max_h: 1,
            kernel_resource_id: 1,
            active_resource_id: 1,
            next_resource_id: 4,
            cursor_resource_id: 0,
            cursor_hot_x: 0,
            cursor_hot_y: 0,
            shared_slots: {
                let mut slots = ScanoutSlots::default();
                slots.attach(SharedSlot { resource_id: 2, shared_id: 20, width: 1, height: 1 });
                slots.attach(SharedSlot { resource_id: 3, shared_id: 30, width: 1, height: 1 });
                slots
            },
            fence_seq: 0,
            failed: false,
            reset_confirmed: false,
        }
    }
}

#[test]
fn unconfirmed_reset_keeps_all_resident_pins() {
    let mut device = FakeDevice::new();
    let mut gpu = device.driver();
    gpu.failed = true;
    assert!(gpu.release_shared_slots().is_empty());
    assert_eq!(gpu.shared_slots.entries().len(), 2);
    let mut pins = SharedPins::default();
    assert_eq!(
        gpu.present_shared(99, &[PhysicalAddress::from_usize(0x1000)], 1, 1, &[], &mut pins),
        Err(DisplayError::DeviceLost)
    );
    assert!(!pins.retained);
    assert!(pins.retired.is_empty());
    assert_eq!(gpu.queues[0].avail_idx, 0);
}

#[test]
fn bad_unref_completion_preserves_ownership_until_confirmed_reset() {
    let mut device = FakeDevice::new();
    // used.idx = 1, but the completion refers to descriptor 7 instead of 0.
    device.ring[512] = (7 << 32) | (1 << 16);
    let mut gpu = device.driver();
    assert_eq!(gpu.retire_oldest_shared_slot(), Err(DisplayError::DeviceLost));
    assert!(gpu.reset_confirmed);
    assert_eq!(gpu.shared_slots.entries().len(), 2);
    assert_eq!(gpu.release_shared_slots().as_slice(), [20, 30]);
    assert!(gpu.release_shared_slots().is_empty());
}

#[test]
fn attach_rejects_completions_with_wrong_descriptor_identity() {
    let mut device = FakeDevice::new();
    device.ring[512] = (7 << 32) | (1 << 16);
    let mut gpu = device.driver();
    assert_eq!(
        gpu.submit_attach_backing_pages(4, 1),
        Err(DisplayError::DeviceLost)
    );
    assert_eq!(gpu.queues[0].used_idx, 0);
}


#[test]
fn cursor_bad_completion_quarantines_all_shared_scratch_before_retry() {
    let mut device = FakeDevice::new();
    device.ring[512] = (7 << 32) | (1 << 16);
    let mut gpu = device.driver();
    assert_eq!(gpu.move_cursor(1, 1, true), Err(DisplayError::DeviceLost));
    assert!(gpu.failed);
    assert_eq!(gpu.queues[1].used_idx, 0);
    assert_eq!(gpu.move_cursor(2, 2, true), Err(DisplayError::DeviceLost));
    assert_eq!(gpu.queues[1].avail_idx, 1);
}

#[test]
fn recovered_fixed_vga_never_accepts_new_shared_slots_or_unknown_fences() {
    let mut device = FakeDevice::new();
    let mut gpu = device.driver();
    gpu.failed = true;
    assert!(gpu.usable_framebuffer().is_none());
    gpu.reset_confirmed = true;
    assert_eq!(gpu.release_shared_slots().as_slice(), [20, 30]);
    let before = gpu.fence_seq;
    let fb = Framebuffer { address: 0x1234, width: 1, height: 1, pitch: 4 };
    // Synthetic proof of already-qualified legacy dispatch only; activation
    // and register/mapping checks are exercised by the native fixture.
    gpu.legacy_framebuffer = Some(fb);
    assert_eq!(gpu.usable_framebuffer().unwrap().address, fb.address);
    let mut pins = SharedPins::default();
    assert_eq!(gpu.present_shared(41, &[], 1, 1, &[], &mut pins), Err(DisplayError::Unsupported));
    assert!(!pins.retained && pins.retired.is_empty());
    assert_eq!(gpu.set_mode(2, 1), Err(DisplayError::Unsupported));
    assert_eq!(gpu.set_cursor(&[0], 1, 1, 0, 0), Err(DisplayError::Unsupported));
    assert_eq!(gpu.move_cursor(0, 0, true), Err(DisplayError::Unsupported));
    assert_eq!(gpu.fence_seq, before);
    assert!(!gpu.fence_completed(before + 1));
    assert_eq!(gpu.queues[0].avail_idx, 0);
}

#[test]
fn rejects_malformed_used_lengths_before_response_decode() {
    // Correct used index/head but an impossible device-written length.
    for written in [0u64, 23, 25] {
        let mut device = FakeDevice::new();
        device.ring[512] = 1 << 16;
        device.ring[513] = written;
        let mut gpu = device.driver();
        assert_eq!(
            gpu.submit_nodata(&CtrlHdr::new(VIRTIO_GPU_CMD_RESOURCE_FLUSH)),
            Err(DisplayError::DeviceLost)
        );
        assert!(gpu.failed && gpu.reset_confirmed);
        assert_eq!(gpu.queues[0].used_idx, 1);
    }
}

#[test]
fn pending_cursor_prevents_control_scratch_overwrite() {
    let mut device = FakeDevice::new();
    device.command[0] = 0x1122334455667788;
    let mut gpu = device.driver();
    gpu.queues[1].avail_idx = 1;
    assert_eq!(
        gpu.submit_nodata(&CtrlHdr::new(VIRTIO_GPU_CMD_RESOURCE_FLUSH)),
        Err(DisplayError::DeviceLost)
    );
    assert_eq!(device.command[0], 0x1122334455667788);
    assert_eq!(gpu.queues[0].avail_idx, 0);
}

#[test]
fn stale_batch_completion_quarantines_before_new_scratch_or_public_fence() {
    let mut device = FakeDevice::new();
    device.command[0] = 0x1122334455667788;
    device.ring[512] = 1 << 16;
    let mut gpu = device.driver();
    gpu.cur_w = 4;
    gpu.cur_h = 1;
    gpu.shared_slots.entries()[0].width = 4;
    gpu.active_resource_id = 2;
    let mut pins = SharedPins::default();
    assert_eq!(gpu.present_shared(20, &[PhysicalAddress::from_usize(0x1000)],
        4, 1, &[(0,0,1,1),(3,0,1,1)], &mut pins),
        Err(DisplayError::DeviceLost));
    assert!(gpu.failed && gpu.reset_confirmed);
    assert_eq!(device.command[0], 0x1122334455667788);
    assert_eq!(gpu.queues[0].avail_idx, 0);
    assert_eq!(gpu.fence_seq, 0);
    assert_eq!(gpu.shared_slots.entries().len(), 2);
    assert!(!pins.retained && pins.retired.is_empty());
    assert!(!gpu.fence_completed(1));
    let mut retired = gpu.release_shared_slots().as_slice().to_vec();
    retired.sort_unstable();
    assert_eq!(retired, [20,30]);
}

#[test]
fn incomplete_published_batch_keeps_independent_dma_and_never_flushes_or_advances_fence() {
    let mut device = FakeDevice::new();
    let mut gpu = device.driver();
    gpu.cur_w = 4;
    gpu.cur_h = 1;
    gpu.shared_slots.entries()[0].width = 4;
    gpu.active_resource_id = 2;
    let mut pins = SharedPins::default();
    let regions = [(0,0,1,1),(3,0,1,1)];
    // This fake device never publishes a used element. Both transfers are
    // exposed, but a flush cannot be emitted before either fence is proven.
    assert_eq!(gpu.present_shared(20, &[PhysicalAddress::from_usize(0x1000)],
        4, 1, &regions, &mut pins), Err(DisplayError::DeviceLost));
    let first = unsafe { core::ptr::read_volatile(device.command.as_ptr().cast::<CmdTransferToHost2d>()) };
    let second = unsafe { core::ptr::read_volatile(device.command.as_ptr().add(16).cast::<CmdTransferToHost2d>()) };
    assert_eq!(first.hdr.cmd_type, VIRTIO_GPU_CMD_TRANSFER_TO_HOST_2D);
    assert_eq!(second.hdr.cmd_type, first.hdr.cmd_type);
    assert_ne!(first.hdr.fence_id, second.hdr.fence_id);
    assert_eq!((first.offset, second.offset), (0, 12));
    let ring = device.ring.as_ptr() as usize;
    let avail = ring + gpu.queues[0].layout.avail();
    assert_eq!(unsafe { core::ptr::read_volatile((avail + 2) as *const u16) }, 2);
    assert_eq!(unsafe { core::ptr::read_volatile((avail + 4) as *const u16) }, 0);
    assert_eq!(unsafe { core::ptr::read_volatile((avail + 6) as *const u16) }, 2);
    // Each two-descriptor chain has a distinct request and write-only response.
    let desc = |slot: usize, offset: usize| unsafe {core::ptr::read_volatile(
        (ring + slot * DESC_BYTES + offset) as *const u64
    )};
    assert_eq!((desc(0,0), desc(1,0), desc(2,0), desc(3,0)), (0,64,128,192));
    assert_eq!(gpu.queues[0].avail_idx, 2);
    assert_eq!(gpu.queues[0].used_idx, 0);
    assert_eq!(gpu.fence_seq, 0);
    assert!(gpu.failed && gpu.reset_confirmed);
    assert_eq!(gpu.shared_slots.entries().len(), 2);
    assert_eq!(gpu.present_shared(20, &[PhysicalAddress::from_usize(0x1000)],
        4, 1, &regions, &mut pins), Err(DisplayError::DeviceLost));
    assert_eq!(gpu.queues[0].avail_idx, 2);
}

#[test]
fn exhausted_namespaces_never_publish_or_reuse_resources() {
    let mut device = FakeDevice::new();
    let mut gpu = device.driver();
    gpu.next_resource_id = u32::MAX;
    assert_eq!(gpu.ensure_cursor_resource(), Err(DisplayError::Unavailable));
    assert_eq!(gpu.next_resource_id, u32::MAX);
    gpu.fence_seq = u64::MAX;
    let mut pins = SharedPins::default();
    assert_eq!(gpu.present_shared(20, &[PhysicalAddress::from_usize(0x1000)],
        1, 1, &[], &mut pins), Err(DisplayError::Unavailable));
    assert!(!gpu.fence_completed(0));
    assert!(gpu.fence_completed(u64::MAX));
    assert_eq!(gpu.shared_slots.oldest().unwrap().shared_id, 20);
    assert_eq!(gpu.queues[0].avail_idx, 0);
    assert!(!pins.retained && pins.retired.is_empty());
}

#[test]
fn monitor_preference_cannot_expand_scanout_budget_or_duplicate_modes() {
    let mut device = FakeDevice::new();
    let mut gpu = device.driver();
    gpu.max_w = 2560;
    gpu.max_h = 1440;
    gpu.budget_px = 1920 * 1080;
    let mut modes = [Mode { width: 0, height: 0 }; 10];
    gpu.preferred = Some(Mode { width: 1920, height: 1080 });
    let count = gpu.query_modes(&mut modes);
    assert_eq!((modes[0].width, modes[0].height), (1920, 1080));
    assert_eq!(modes[..count].iter().filter(|m| m.width == 1920).count(), 1);
    gpu.preferred = Some(Mode { width: 2560, height: 1440 });
    assert_eq!(gpu.query_modes(&mut modes), count);
    assert_eq!((modes[0].width, modes[0].height), (1024, 768));
    assert!(!modes[..count].iter().any(|m| m.width == 2560));
    assert_eq!(gpu.query_modes(&mut []), 0);
}
