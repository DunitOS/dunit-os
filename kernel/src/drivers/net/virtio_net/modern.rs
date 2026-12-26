//! Modern VirtIO-net-specific policy on the shared, bounded PCI_CFG owner.
use super::{config, Queue, StartError, FEATURE_MAC, FEATURE_STATUS, RX_QUEUE, TX_QUEUE};
use crate::drivers::pci::PciDevice;
use crate::virtio_modern_pci::{ClaimError, Owner, QueueBinding};
use core::cell::Cell;

const QUEUES: [u16; 2] = [RX_QUEUE, TX_QUEUE];
const MODERN_ID: u16 = 0x1041;

pub(super) struct ModernNet {
    owner: Owner,
    bindings: [Option<QueueBinding>; 2],
    mac: [u8; 6],
    features: u32,
    generation: Cell<u8>,
    link: Cell<bool>,
}
impl ModernNet {
    pub(super) fn open(dev: PciDevice) -> Result<Self, StartError> {
        let class_revision = config(dev, 0x08);
        // Unlike the transitional revision-0 layout, the modern-only PCI
        // function advertises revision >= 1. The programming interface is
        // the next byte, not the revision (real QEMU 1041 uses revision 1).
        if (dev.vendor_id, dev.device_id, dev.class_code, dev.subclass) != (0x1af4, MODERN_ID, 2, 0)
            || class_revision as u8 == 0 || (class_revision >> 8) as u8 != 0 { return Err(StartError::Device); }
        let owner = Owner::claim(dev, MODERN_ID, 6).map_err(|e| match e {
            ClaimError::Unsupported(reason) => {
                crate::serial_write("[NET:virtio] modern claim refused: "); crate::serial_write(reason); crate::serial_write("\r\n");
                StartError::Device
            }
            ClaimError::Unconfirmed => { crate::serial_write("[NET:virtio] modern inherited PCI command unconfirmed\r\n"); StartError::Quarantined }
        })?;
        if owner.reset_clear(&QUEUES).is_none() {
            crate::serial_write("[NET:virtio] modern inherited reset or queue clearance unconfirmed\r\n");
            return Err(StartError::Quarantined);
        }
        Ok(Self { owner, bindings: [None;2], mac: [0;6], features: 0, generation: Cell::new(0), link: Cell::new(false) })
    }
    fn snapshot(&self, features: u32) -> Option<([u8; 6], bool, u8)> {
        if features & FEATURE_MAC == 0 { return None; }
        for _ in 0..8 {
            let before = self.owner.generation()?;
            let mut mac = [0;6];
            for (i, b) in mac.iter_mut().enumerate() {
                *b = self.owner.read_device(i as u32, 1)? as u8;
            }
            let link = features & FEATURE_STATUS == 0 || self.owner.read_device(6, 2)? & 1 != 0;
            let after = self.owner.generation()?;
            if before == after {
                return (mac != [0;6] && mac[0] & 1 == 0).then_some((mac, link, after));
            }
        }
        None
    }
    pub(super) fn probe(mut self) -> Option<([u8;6], bool)> {
        let result = match self.owner.offered() {
            Some(features) => match self.snapshot(features) {
                Some((mac, link, _)) => Some((mac,link)),
                None => { crate::serial_write("[NET:virtio] modern MAC/config snapshot unavailable\r\n"); None }
            },
            None => { crate::serial_write("[NET:virtio] modern VERSION_1 feature probe refused\r\n"); None }
        };
        if self.stop() { result } else { crate::serial_write("[NET:virtio] modern probe retirement unconfirmed\r\n"); None }
    }
    pub(super) fn prepare(&mut self) -> Option<([u8;6], u32, usize, usize)> {
        let offered = self.owner.offered()?;
        let features = offered & (FEATURE_MAC | FEATURE_STATUS);
        if features & FEATURE_MAC == 0 { return None; }
        self.owner.negotiate(offered, features)?;
        self.owner.mask_config_msix()?;
        let rx = self.owner.binding(RX_QUEUE)?;
        let tx = self.owner.binding(TX_QUEUE)?;
        let (mac, link, generation) = self.snapshot(features)?;
        self.mac = mac;
        self.features = features;
        self.generation.set(generation);
        self.link.set(link);
        self.bindings = [Some(rx),Some(tx)];
        Some((mac,features,rx.size,tx.size))
    }
    pub(super) fn install(&self, index: u16, queue: &Queue) -> bool {
        self.bindings.get(usize::from(index)).copied().flatten().is_some_and(|binding| {
            self.owner.install(binding, queue.dma.physical() as u64, queue.layout.ring).is_some()
        })
    }
    pub(super) fn bus_master(&self, enabled: bool) -> bool {
        if enabled { self.owner.enable_master() } else { self.owner.disable_master() }
    }
    pub(super) fn start_device(&self) -> bool { self.owner.driver_ready().is_some() && self.healthy() }
    fn refresh_config(&self) -> bool {
        let Some(generation) = self.owner.generation() else { return false; };
        if generation == self.generation.get() { return true; }
        // Link changes are legal and do not revoke the queue. An unexpected
        // changed MAC cannot silently inherit the existing session identity.
        let Some((mac, link, consistent)) = self.snapshot(self.features) else { return false; };
        if mac != self.mac { return false; }
        self.generation.set(consistent);
        self.link.set(link);
        true
    }
    pub(super) fn healthy(&self) -> bool { self.owner.healthy() && self.refresh_config() }
    pub(super) fn link_up(&self) -> bool { self.healthy() && self.link.get() }
    pub(super) fn notify(&self, index:u16) -> bool {
        self.healthy() && self.bindings.get(usize::from(index)).copied().flatten().is_some_and(|binding| self.owner.notify(binding))
    }
    pub(super) fn ack_isr(&self) -> bool { self.owner.ack_isr() }
    pub(super) fn stop(&mut self) -> bool { self.owner.stop(&QUEUES) }
}
