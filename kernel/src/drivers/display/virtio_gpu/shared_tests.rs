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
            budget_px: 1,
            cur_w: 1,
            cur_h: 1,
            max_w: 1,
            max_h: 1,
            kernel_resource_id: 1,
            active_resource_id: 1,
            next_resource_id: 4,
            cursor_resource_id: 0,
            cursor_hot_x: 0,
            cursor_hot_y: 0,
            shared_slots: vec![
                SharedSlot { resource_id: 2, shared_id: 20, width: 1, height: 1 },
                SharedSlot { resource_id: 3, shared_id: 30, width: 1, height: 1 },
            ],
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
    assert_eq!(gpu.shared_slots.len(), 2);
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
    assert_eq!(gpu.shared_slots.len(), 2);
    assert_eq!(gpu.release_shared_slots(), [20, 30]);
    assert!(gpu.release_shared_slots().is_empty());
}

#[test]
fn attach_rejects_completions_with_wrong_descriptor_identity() {
    let mut device = FakeDevice::new();
    device.ring[512] = (7 << 32) | (1 << 16);
    let mut gpu = device.driver();
    assert_eq!(
        gpu.submit_attach_backing_pages(4, &[PhysicalAddress::from_usize(0x1000)], 4),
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
