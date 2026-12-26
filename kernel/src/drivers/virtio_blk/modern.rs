//! Modern-only block device-specific feature, capacity and completion policy.
//! Shared PCI_CFG owner owns transport identity, queues and retirement checks.
use super::{Layout, VirtioBlkDma, MAX_QUEUE_PAGES, PAGE_SIZE,
    VIRTIO_BLK_F_CONFIG_WCE, VIRTIO_BLK_F_FLUSH, VIRTIO_BLK_F_RO};
use crate::drivers::pci::PciDevice;
use crate::virtio_modern_pci::{Owner, QueueBinding};

const WRITEBACK: u32 = 32;
const QUEUES: [u16; 1] = [0];

pub(super) struct Modern {
    owner: Owner,
    binding: Option<QueueBinding>,
    generation: u8,
}
impl Modern {
    pub(super) fn claim(dev: PciDevice) -> Option<Self> {
        Some(Self { owner: Owner::claim(dev, 0x1042, 8).ok()?, binding: None, generation: 0 })
    }
    fn set_write_through(&self) -> Option<()> {
        self.owner.write_device(WRITEBACK, 1, 0)?;
        (self.owner.read_device(WRITEBACK, 1)? == 0).then_some(())
    }
    fn capacity(&self) -> Option<(u64, u8)> {
        for _ in 0..8 {
            let before = self.owner.generation()?;
            let low = self.owner.read_device(0, 4)?;
            let high = self.owner.read_device(4, 4)?;
            let after = self.owner.generation()?;
            if before == after {
                let size = u64::from(low) | (u64::from(high) << 32);
                return (size != 0).then_some((size, after));
            }
        }
        None
    }
    pub(super) fn prepare(&mut self) -> Option<(Layout, u64, bool, bool)> {
        self.owner.reset_clear(&QUEUES)?;
        let low = self.owner.offered()?;
        let readonly = low & VIRTIO_BLK_F_RO != 0;
        let cache = VIRTIO_BLK_F_FLUSH | VIRTIO_BLK_F_CONFIG_WCE;
        let flush = !readonly && low & cache == cache;
        // Preserve the established per-write durability contract.
        let accepted = (low & VIRTIO_BLK_F_RO) | if flush { cache } else { 0 };
        self.owner.negotiate(low, accepted)?;
        if flush { self.set_write_through()?; }
        self.owner.mask_config_msix()?;
        let binding = self.owner.binding(0)?;
        let size = binding.size;
        let layout = Layout::new(size).filter(|l| size >= 3 && l.bytes() <= MAX_QUEUE_PAGES * PAGE_SIZE)?;
        self.binding = Some(binding);
        let (capacity, generation) = self.capacity()?;
        self.generation = generation;
        Some((layout, capacity, readonly, flush))
    }
    pub(super) fn start(&mut self, dma: &VirtioBlkDma, capacity: u64, flush: bool) -> Option<()> {
        // Mask queue notifications before publishing any DMA address.
        unsafe { core::ptr::write_volatile((dma.queue_virt + dma.layout.avail()) as *mut u16, 1u16.to_le()); }
        self.owner.install(self.binding?, dma.queue_phys as u64, dma.layout)?;
        if !self.owner.enable_master() { return None; }
        self.owner.driver_ready()?;
        if flush && self.owner.read_device(WRITEBACK, 1)? != 0 { return None; }
        let (actual, generation) = self.capacity()?;
        if actual != capacity { return None; }
        self.generation = generation;
        Some(())
    }
    fn healthy(&self) -> bool { self.owner.healthy() && self.owner.generation() == Some(self.generation) }
    pub(super) fn notify(&self) -> bool {
        self.healthy() && self.binding.is_some_and(|binding| self.owner.notify(binding))
    }
    pub(super) fn completed(&self) -> bool { self.healthy() && self.owner.ack_isr() }
    pub(super) fn stop(&self) -> bool { self.owner.stop(&QUEUES) }
}
