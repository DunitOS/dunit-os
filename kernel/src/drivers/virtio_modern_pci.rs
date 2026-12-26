//! Bounded device-local PCI_CFG transport for the polled modern x86 owners.
//! No BAR sizing/mapping or app ABI. DMA pages belong to each device driver;
//! no release is permitted before this transport confirms reset/retirement.
use crate::drivers::pci::{self, PciDevice};
use crate::virtio_pci_caps::{discover, PciCfg, Region, RegionKind};
use crate::virtio_split_ring::Layout;
use core::sync::atomic::{fence, Ordering};

pub(crate) const ACKNOWLEDGE: u8 = 1;
pub(crate) const DRIVER: u8 = 2;
pub(crate) const FEATURES_OK: u8 = 8;
pub(crate) const READY: u8 = ACKNOWLEDGE | DRIVER | FEATURES_OK | 4;
const MASTER: u16 = 4;
const INTX_DISABLE: u16 = 1 << 10;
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
const NO_VECTOR: u32 = 0xffff;

#[derive(Debug)]
pub(crate) enum ClaimError { Unsupported(&'static str), Unconfirmed }
#[derive(Clone, Copy)]
pub(crate) struct QueueBinding { index: u16, pub size: usize, notify_offset: u32 }
pub(crate) struct Owner {
    dev: PciDevice,
    cfg: PciCfg,
    common: Region,
    notify: Region,
    isr: Region,
    device: Option<Region>,
    command: u16,
}

impl Owner {
    pub(crate) fn claim(dev: PciDevice, expected_id: u16, required_config: u32) -> Result<Self, ClaimError> {
        if dev.vendor_id != 0x1af4 || dev.device_id != expected_id { return Err(ClaimError::Unsupported("PCI identity")); }
        let caps = discover(|offset| Some(pci::read_config(dev.bus, dev.device, dev.function, offset as u8))).map_err(|_| ClaimError::Unsupported("malformed PCI capabilities"))?;
        if caps.message_interrupts_enabled { return Err(ClaimError::Unsupported("message interrupts enabled")); }
        let cfg = caps.pci_cfg.ok_or(ClaimError::Unsupported("missing PCI_CFG"))?;
        let find = |kind| caps.regions().find(|r| r.kind == kind).ok_or(ClaimError::Unsupported("missing or malformed register region"));
        let common = find(RegionKind::Common)?;
        let notify = find(RegionKind::Notify)?;
        let isr = find(RegionKind::Isr)?;
        // Entropy has no device-specific configuration structure. Keep that
        // capability optional only when the exact device owner needs no bytes.
        let device = caps.regions().find(|r| r.kind == RegionKind::Device);
        if required_config != 0 && device.is_none() { return Err(ClaimError::Unsupported("missing device configuration")); }
        let selected = [Some(common), Some(notify), Some(isr), device];
        for (i, r) in selected.iter().enumerate().filter_map(|(i,r)| r.as_ref().map(|r|(i,r))) {
            let end = r.offset.checked_add(r.length).ok_or(ClaimError::Unsupported("missing or malformed register region"))?;
            for previous in selected[..i].iter().flatten() {
                if previous.bar_index == r.bar_index && previous.offset < end
                    && r.offset < previous.offset.checked_add(previous.length).ok_or(ClaimError::Unsupported("missing or malformed register region"))? {
                    return Err(ClaimError::Unsupported("overlapping or insufficient register extent"));
                }
            }
        }
        cfg.access(common, QUEUE_DEVICE + 4, 4).ok_or(ClaimError::Unsupported("missing or malformed register region"))?;
        if let Some(device) = device {
            if device.length < required_config { return Err(ClaimError::Unsupported("overlapping or insufficient register extent")); }
            cfg.access(device, 0, 1).ok_or(ClaimError::Unsupported("missing or malformed register region"))?;
        }
        cfg.access(isr, 0, 1).ok_or(ClaimError::Unsupported("missing or malformed register region"))?;
        cfg.access(notify, 0, 2).ok_or(ClaimError::Unsupported("missing or malformed register region"))?;
        let inherited = pci::command(dev);
        if inherited == u16::MAX { return Err(ClaimError::Unsupported("PCI command unavailable")); }
        let command = inherited & !MASTER;
        if !pci::set_command_checked(dev, command | INTX_DISABLE) { return Err(ClaimError::Unconfirmed); }
        Ok(Self { dev, cfg, common, notify, isr, device, command })
    }
    fn access(&self, region: Region, at: u32, width: u8, value: Option<u32>) -> Option<u32> {
        pci::virtio_cfg_access(self.dev, self.cfg.access(region, at, width)?, value)
    }
    fn read(&self, at: u32, width: u8) -> Option<u32> { self.access(self.common, at, width, None) }
    fn write(&self, at: u32, width: u8, value: u32) -> Option<()> { self.access(self.common, at, width, Some(value)).map(|_| ()) }
    fn checked(&self, at: u32, width: u8, value: u32) -> Option<()> {
        self.write(at, width, value)?;
        (self.read(at, width)? == value).then_some(())
    }
    pub(crate) fn read_device(&self, at: u32, width: u8) -> Option<u32> { self.access(self.device?, at, width, None) }
    pub(crate) fn write_device(&self, at: u32, width: u8, value: u32) -> Option<()> { self.access(self.device?, at, width, Some(value)).map(|_| ()) }
    pub(crate) fn generation(&self) -> Option<u8> { Some(self.read(CONFIG_GENERATION, 1)? as u8) }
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
    fn select_queue(&self, index: u16) -> Option<()> {
        if u32::from(index) >= self.read(NUM_QUEUES, 2)? { return None; }
        self.checked(QUEUE_SELECT, 2, u32::from(index))
    }
    fn clear_queue(&self, index: u16) -> Option<()> {
        self.select_queue(index)?;
        if self.read(QUEUE_ENABLE, 2)? != 0 { return None; }
        for at in [QUEUE_DESC, QUEUE_DRIVER, QUEUE_DEVICE] { self.address(at, 0)?; }
        Some(())
    }
    pub(crate) fn reset_clear(&self, queues: &[u16]) -> Option<()> {
        self.reset()?;
        for &index in queues { self.clear_queue(index)?; }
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
    pub(crate) fn offered(&self) -> Option<u32> {
        self.checked(DEVICE_STATUS, 1, u32::from(ACKNOWLEDGE))?;
        self.checked(DEVICE_STATUS, 1, u32::from(ACKNOWLEDGE | DRIVER))?;
        let low = self.features(0)?;
        let high = self.features(1)?;
        (low != u32::MAX && high != u32::MAX && high & VERSION_1_HI != 0).then_some(low)
    }
    pub(crate) fn negotiate(&self, offered: u32, implemented: u32) -> Option<()> {
        if implemented & !offered != 0 { return None; }
        self.accept_features(0, implemented)?;
        self.accept_features(1, VERSION_1_HI)?;
        self.checked(DEVICE_STATUS, 1, u32::from(ACKNOWLEDGE | DRIVER | FEATURES_OK))
    }
    pub(crate) fn mask_config_msix(&self) -> Option<()> { self.checked(CONFIG_MSIX, 2, NO_VECTOR) }
    /// A binding names one reported queue and a checked notification location.
    /// The caller validates its own size/resource budget before allocation.
    pub(crate) fn binding(&self, index: u16) -> Option<QueueBinding> {
        self.select_queue(index)?;
        if self.read(QUEUE_ENABLE, 2)? != 0 { return None; }
        self.checked(QUEUE_MSIX, 2, NO_VECTOR)?;
        let size = self.read(QUEUE_SIZE, 2)? as usize;
        let off = self.read(QUEUE_NOTIFY_OFF, 2)?;
        let notify_offset = off.checked_mul(self.notify.notify_multiplier?)?;
        self.cfg.access(self.notify, notify_offset, 2)?;
        Some(QueueBinding { index, size, notify_offset })
    }
    /// All RAM is already owned and retained by the driver before this first
    /// pointer write. With BME off the only publish step is enabling the queue.
    pub(crate) fn install(&self, binding: QueueBinding, phys: u64, layout: Layout) -> Option<()> {
        if pci::command(self.dev) != self.command | INTX_DISABLE || layout.size() != binding.size || phys == 0 || phys & 15 != 0 { return None; }
        self.select_queue(binding.index)?;
        if self.read(QUEUE_ENABLE, 2)? != 0 || self.read(QUEUE_SIZE, 2)? as usize != binding.size
            || self.read(QUEUE_NOTIFY_OFF, 2)?.checked_mul(self.notify.notify_multiplier?)? != binding.notify_offset { return None; }
        self.address(QUEUE_DESC, phys)?;
        self.address(QUEUE_DRIVER, phys.checked_add(layout.avail() as u64)?)?;
        self.address(QUEUE_DEVICE, phys.checked_add(layout.used() as u64)?)?;
        fence(Ordering::Release);
        self.checked(QUEUE_ENABLE, 2, 1)
    }
    pub(crate) fn enable_master(&self) -> bool {
        pci::command(self.dev) == self.command | INTX_DISABLE
            && pci::set_command_checked(self.dev, self.command | INTX_DISABLE | MASTER)
    }
    pub(crate) fn disable_master(&self) -> bool { pci::set_command_checked(self.dev, self.command | INTX_DISABLE) }
    pub(crate) fn driver_ready(&self) -> Option<()> { self.checked(DEVICE_STATUS, 1, u32::from(READY)) }
    pub(crate) fn healthy(&self) -> bool {
        pci::command(self.dev) == self.command | INTX_DISABLE | MASTER && self.read(DEVICE_STATUS, 1) == Some(u32::from(READY))
    }
    pub(crate) fn notify(&self, binding: QueueBinding) -> bool {
        self.healthy() && self.access(self.notify, binding.notify_offset, 2, Some(u32::from(binding.index))).is_some()
    }
    pub(crate) fn ack_isr(&self) -> bool { self.access(self.isr, 0, 1, None).is_some() }
    pub(crate) fn stop(&self, queues: &[u16]) -> bool {
        if !self.disable_master() { return false; }
        let retired = self.reset_clear(queues).is_some() && self.ack_isr();
        fence(Ordering::SeqCst);
        if retired && pci::set_command_checked(self.dev, self.command) { return true; }
        let _ = self.disable_master();
        false
    }
}
