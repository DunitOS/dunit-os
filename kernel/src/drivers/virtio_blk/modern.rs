//! A deliberately narrow modern-only VirtIO PCI block owner. Use the standard
//! indirect PCI_CFG window, not an unverified CPU BAR aperture. All accesses
//! are device-local, naturally sized and bounded by decoded capabilities.
use super::{Layout, VirtioBlkDma, MAX_QUEUE_PAGES, PAGE_SIZE, STATUS_ACKNOWLEDGE,
    STATUS_DRIVER, STATUS_DRIVER_OK, VIRTIO_BLK_F_CONFIG_WCE, VIRTIO_BLK_F_FLUSH,
    VIRTIO_BLK_F_RO};
use crate::drivers::pci::{self, PciDevice};
use crate::virtio_pci_caps::{discover, PciCfg, Region, RegionKind};
use core::sync::atomic::{fence, Ordering};

const MASTER: u16 = 4;
const INTX_DISABLE: u16 = 1 << 10;
const FEATURES_OK: u8 = 8;
const READY: u8 = STATUS_ACKNOWLEDGE | STATUS_DRIVER | FEATURES_OK | STATUS_DRIVER_OK;
const VERSION_1_HI: u32 = 1;
const RESET_POLLS: usize = if cfg!(test) { 16 } else { 10_000 };
const DEVICE_FEATURE_SELECT: u32 = 0;
const DEVICE_FEATURE: u32 = 4;
const DRIVER_FEATURE_SELECT: u32 = 8;
const DRIVER_FEATURE: u32 = 12;
const CONFIG_MSIX: u32 = 16;
const NUM_QUEUES: u32 = 18;
const DEVICE_STATUS: u32 = 20;
const CONFIG_GENERATION: u32 = 21;
const QUEUE_SELECT: u32 = 22;
const QUEUE_SIZE: u32 = 24;
const QUEUE_MSIX: u32 = 26;
const QUEUE_ENABLE: u32 = 28;
const QUEUE_NOTIFY_OFF: u32 = 30;
const QUEUE_DESC: u32 = 32;
const QUEUE_DRIVER: u32 = 40;
const QUEUE_DEVICE: u32 = 48;
const WRITEBACK: u32 = 32;
const NO_VECTOR: u32 = 0xffff;

pub(super) struct Modern {
    dev: PciDevice,
    cfg: PciCfg,
    common: Region,
    notify: Region,
    isr: Region,
    device: Region,
    command: u16, // inherited bus mastering is deliberately not restored
    notify_offset: u32,
    generation: u8,
}

impl Modern {
    pub(super) fn claim(dev: PciDevice) -> Option<Self> {
        if dev.vendor_id != 0x1af4 || dev.device_id != 0x1042 { return None; }
        let caps = discover(|offset| Some(pci::read_config(dev.bus, dev.device, dev.function, offset as u8))).ok()?;
        if !pci::message_interrupts_disabled(dev) { return None; }
        let cfg = caps.pci_cfg?;
        let common = caps.regions().find(|r| r.kind == RegionKind::Common)?;
        let notify = caps.regions().find(|r| r.kind == RegionKind::Notify)?;
        let isr = caps.regions().find(|r| r.kind == RegionKind::Isr)?;
        let device = caps.regions().find(|r| r.kind == RegionKind::Device)?;
        let selected = [common, notify, isr, device];
        for (i, r) in selected.iter().enumerate() {
            let end = r.offset.checked_add(r.length)?;
            // Requiring non-overlapping selected structures prevents a malformed
            // common setup write from aliasing another selected device function.
            for previous in &selected[..i] {
                if previous.bar_index == r.bar_index && previous.offset < end
                    && r.offset < previous.offset.checked_add(previous.length)? { return None; }
            }
        }
        cfg.access(common, QUEUE_DEVICE + 4, 4)?;
        cfg.access(device, 4, 4)?;
        cfg.access(isr, 0, 1)?;
        cfg.access(notify, 0, 2)?;
        let inherited = pci::command(dev);
        if inherited == u16::MAX { return None; }
        let command = inherited & !MASTER;
        if !pci::set_command_checked(dev, command | INTX_DISABLE) { return None; }
        // PCI_CFG is a device-local config-space access method. It does not
        // need to enable any I/O or memory BAR decode and cannot reach another
        // endpoint's address space. All data remains in our own split ring.
        Some(Self { dev, cfg, common, notify, isr, device, command, notify_offset: 0, generation: 0 })
    }

    fn access(&self, region: Region, at: u32, width: u8, value: Option<u32>) -> Option<u32> {
        pci::virtio_cfg_access(self.dev, self.cfg.access(region, at, width)?, value)
    }
    fn read(&self, at: u32, width: u8) -> Option<u32> { self.access(self.common, at, width, None) }
    fn write(&self, at: u32, width: u8, value: u32) -> Option<()> {
        self.access(self.common, at, width, Some(value)).map(|_| ())
    }
    fn checked(&self, at: u32, width: u8, value: u32) -> Option<()> {
        self.write(at, width, value)?;
        (self.read(at, width)? == value).then_some(())
    }
    fn reset(&self) -> Option<()> {
        self.write(DEVICE_STATUS, 1, 0)?;
        for _ in 0..RESET_POLLS {
            if self.read(DEVICE_STATUS, 1)? == 0 { return Some(()); }
            core::hint::spin_loop();
        }
        None
    }
    fn address(&self, at: u32, physical: u64) -> Option<()> {
        self.checked(at, 4, physical as u32)?;
        self.checked(at + 4, 4, (physical >> 32) as u32)
    }
    fn clear_queue(&self) -> Option<()> {
        self.checked(QUEUE_SELECT, 2, 0)?;
        if self.read(QUEUE_ENABLE, 2)? != 0 { return None; }
        for at in [QUEUE_DESC, QUEUE_DRIVER, QUEUE_DEVICE] { self.address(at, 0)?; }
        Some(())
    }
    fn features(&self, page: u32) -> Option<u32> {
        self.checked(DEVICE_FEATURE_SELECT, 4, page)?;
        self.read(DEVICE_FEATURE, 4)
    }
    fn accept_features(&self, page: u32, value: u32) -> Option<()> {
        self.checked(DRIVER_FEATURE_SELECT, 4, page)?;
        self.checked(DRIVER_FEATURE, 4, value)
    }
    fn set_write_through(&self) -> Option<()> {
        self.access(self.device, WRITEBACK, 1, Some(0))?;
        (self.access(self.device, WRITEBACK, 1, None)? == 0).then_some(())
    }
    fn capacity(&self) -> Option<(u64, u8)> {
        for _ in 0..8 {
            let before = self.read(CONFIG_GENERATION, 1)? as u8;
            let low = self.access(self.device, 0, 4, None)?;
            let high = self.access(self.device, 4, 4, None)?;
            let after = self.read(CONFIG_GENERATION, 1)? as u8;
            if before == after {
                let size = u64::from(low) | (u64::from(high) << 32);
                return (size != 0).then_some((size, after));
            }
        }
        None
    }
    /// No queue address or DMA permission is published in this phase.
    pub(super) fn prepare(&mut self) -> Option<(Layout, u64, bool, bool)> {
        self.reset()?;
        if self.read(NUM_QUEUES, 2)? == 0 { return None; }
        self.clear_queue()?;
        self.checked(DEVICE_STATUS, 1, u32::from(STATUS_ACKNOWLEDGE))?;
        self.checked(DEVICE_STATUS, 1, u32::from(STATUS_ACKNOWLEDGE | STATUS_DRIVER))?;
        let low = self.features(0)?;
        if self.features(1)? & VERSION_1_HI == 0 { return None; }
        let readonly = low & VIRTIO_BLK_F_RO != 0;
        let cache = VIRTIO_BLK_F_FLUSH | VIRTIO_BLK_F_CONFIG_WCE;
        let flush = !readonly && low & cache == cache;
        // Match the existing per-write durability contract: do not negotiate
        // an uncontrolled volatile write cache. If both features are offered,
        // the device must accept write-through before we use the disk.
        let accepted = (low & VIRTIO_BLK_F_RO) | if flush { cache } else { 0 };
        self.accept_features(0, accepted)?;
        self.accept_features(1, VERSION_1_HI)?;
        self.checked(DEVICE_STATUS, 1, u32::from(STATUS_ACKNOWLEDGE | STATUS_DRIVER | FEATURES_OK))?;
        if flush { self.set_write_through()?; }
        self.checked(CONFIG_MSIX, 2, NO_VECTOR)?;
        self.checked(QUEUE_MSIX, 2, NO_VECTOR)?;
        let size = self.read(QUEUE_SIZE, 2)? as usize;
        let layout = Layout::new(size).filter(|l| size >= 3 && l.bytes() <= MAX_QUEUE_PAGES * PAGE_SIZE)?;
        let off = self.read(QUEUE_NOTIFY_OFF, 2)?;
        self.notify_offset = off.checked_mul(self.notify.notify_multiplier?)?;
        self.cfg.access(self.notify, self.notify_offset, 2)?;
        let (capacity, generation) = self.capacity()?;
        self.generation = generation;
        Some((layout, capacity, readonly, flush))
    }
    /// The caller retains all private pages before the first address write,
    /// including on partial setup. Only an independently confirmed stop may
    /// release them. Queue and payload memory use the existing coherent x86 DMA.
    pub(super) fn start(&mut self, dma: &VirtioBlkDma, capacity: u64, flush: bool) -> Option<()> {
        if pci::command(self.dev) != self.command | INTX_DISABLE { return None; }
        let base = dma.queue_phys as u64;
        self.address(QUEUE_DESC, base)?;
        self.address(QUEUE_DRIVER, base.checked_add(dma.layout.avail() as u64)?)?;
        self.address(QUEUE_DEVICE, base.checked_add(dma.layout.used() as u64)?)?;
        // Suppress queue interrupts in addition to checked PCI INTx masking.
        unsafe { core::ptr::write_volatile((dma.queue_virt + dma.layout.avail()) as *mut u16, 1u16.to_le()); }
        fence(Ordering::Release);
        self.checked(QUEUE_ENABLE, 2, 1)?;
        if !pci::set_command_checked(self.dev, self.command | INTX_DISABLE | MASTER) { return None; }
        self.checked(DEVICE_STATUS, 1, u32::from(READY))?;
        if flush && self.access(self.device, WRITEBACK, 1, None)? != 0 { return None; }
        let (actual, generation) = self.capacity()?;
        if actual != capacity { return None; }
        self.generation = generation;
        Some(())
    }
    pub(super) fn healthy(&self) -> bool {
        pci::command(self.dev) == self.command | INTX_DISABLE | MASTER
            && self.read(DEVICE_STATUS, 1) == Some(u32::from(READY))
            && self.read(CONFIG_GENERATION, 1) == Some(u32::from(self.generation))
    }
    pub(super) fn notify(&self) -> bool {
        self.healthy() && self.access(self.notify, self.notify_offset, 2, Some(0)).is_some()
    }
    pub(super) fn completed(&self) -> bool {
        // Masked INTx status is still read-to-clear. A changed immutable
        // capacity/config or a device-needs-reset must not copy untrusted data.
        self.healthy() && self.access(self.isr, 0, 1, None).is_some()
    }
    pub(super) fn stop(&self) -> bool {
        if !pci::set_command_checked(self.dev, self.command | INTX_DISABLE) { return false; }
        let retired = self.reset().and_then(|_| self.clear_queue()).is_some()
            && self.access(self.isr, 0, 1, None).is_some();
        fence(Ordering::SeqCst);
        if retired && pci::set_command_checked(self.dev, self.command) { return true; }
        // Keep mastering disabled if any later verification failed. Do not retry
        // the claim, publish a device or recycle potentially referenced frames.
        let _ = pci::set_command_checked(self.dev, self.command | INTX_DISABLE);
        false
    }
}
