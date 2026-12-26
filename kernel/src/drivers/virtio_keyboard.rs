//! Modern-only PCI VirtIO keyboard, polled at the existing deferred tick.
//! No new input rights, interrupt mode, arbitrary device DMA or LED output.
use super::{dma::DmaRegion, keyboard, pci::{self, PciDevice}};
use crate::{sync::SpinLock, virtio_modern_pci::{ClaimError, Owner, QueueBinding}, virtio_split_ring::{before_notify, Layout, DESC_BYTES}};
use core::{ptr::{read_volatile, write_volatile}, sync::atomic::{AtomicBool, Ordering}};

#[path = "virtio_keyboard_state.rs"]
mod state;
use state::{Event, Keys};

const DEVICE_ID: u16 = 0x1052;
const QUEUES: [u16; 2] = [0, 1];
// Native QEMU 10 modern input exposes 1024 entries on both queues.
// Bound ring storage to 8 pages per queue and event data to 2 pages.
const MAX_ENTRIES: usize = 1024;
const MAX_CANDIDATES: usize = 4;
const EVENT_BYTES: usize = 8;
const CONFIG_BYTES: u32 = 136;
const EV_BITS: u32 = 0x11;
const EV_KEY: u32 = 1;
const CONFIG_SELECT: u32 = 0;
const CONFIG_SUBSEL: u32 = 1;
const CONFIG_SIZE: u32 = 2;
const CONFIG_DATA: u32 = 8;
const MAX_BITMAP: usize = 128;
const DESC_WRITE: u16 = 2;

struct Dma {
    events: DmaRegion,
    status: DmaRegion,
    buffers: DmaRegion,
}
impl Dma {
    fn publish(&mut self) {
        self.events.publish(); self.status.publish(); self.buffers.publish();
    }
    unsafe fn retire_after_reset(&mut self) {
        // Both queues are disabled, zero addresses and BME off were read back.
        self.events.retire_after_reset(); self.status.retire_after_reset(); self.buffers.retire_after_reset();
    }
}
pub(super) struct Device {
    owner: Owner,
    binding: QueueBinding,
    layout: Layout,
    dma: Dma,
    avail_idx: u16,
    used_idx: u16,
    keys: Keys,
}
// Deliberately one polled keyboard. An uncertain startup or retirement cannot
// produce another claim of stale physical DMA addresses.
static STARTED: AtomicBool = AtomicBool::new(false);
static ACTIVE: SpinLock<Option<Device>> = SpinLock::new(None);

pub(super) fn init() {
    if STARTED.swap(true, Ordering::AcqRel) { return; }
    let mut device = None;
    let mut candidates = 0;
    let mut failed = false;
    pci::for_each_device(|dev| {
        if failed || device.is_some() || candidates >= MAX_CANDIDATES || dev.vendor_id != 0x1af4 || dev.device_id != DEVICE_ID { return; }
        candidates += 1;
        match claim(dev) {
            Ok(Some(d)) => device = Some(d),
            Ok(None) => crate::serial_write("[VIRTIO-KBD] not keyboard; no DMA published\r\n"),
            Err(reason) => {
                failed = true;
                crate::serial_write("[VIRTIO-KBD] init failed: "); crate::serial_write(reason); crate::serial_write("\r\n");
            }
        }
    });
    if let Some(device) = device {
        *ACTIVE.lock() = Some(device);
    }
}

/// Query the actual EV_KEY capability bitmap, not a model name or PCI ID
/// alone. The select/subsel bytes and generation/size/payload must be stable.
fn is_keyboard(owner: &Owner) -> Option<bool> {
    owner.write_device(CONFIG_SELECT, 1, EV_BITS)?;
    owner.write_device(CONFIG_SUBSEL, 1, EV_KEY)?;
    for _ in 0..3 {
        let generation = owner.generation()?;
        if owner.read_device(CONFIG_SELECT, 1)? != EV_BITS || owner.read_device(CONFIG_SUBSEL, 1)? != EV_KEY { return None; }
        let size = usize::try_from(owner.read_device(CONFIG_SIZE, 1)?).ok()?;
        if size > MAX_BITMAP { return None; }
        let mut a = [0u8; MAX_BITMAP];
        let mut b = [0u8; MAX_BITMAP];
        for (i, dst) in a[..size].iter_mut().enumerate() {
            *dst = u8::try_from(owner.read_device(CONFIG_DATA + i as u32, 1)?).ok()?;
        }
        for (i, dst) in b[..size].iter_mut().enumerate() {
            *dst = u8::try_from(owner.read_device(CONFIG_DATA + i as u32, 1)?).ok()?;
        }
        if owner.generation()? == generation && owner.read_device(CONFIG_SIZE, 1)? as usize == size && a == b {
            return Some(state::keyboard_capabilities(&a[..size]));
        }
    }
    None
}

fn bounded_layout(binding: QueueBinding) -> Option<Layout> {
    Layout::new(binding.size).filter(|layout| layout.size() <= MAX_ENTRIES)
}

fn prepare(owner: &Owner) -> Result<Option<(QueueBinding, Layout, QueueBinding, Layout, Dma, u16)>, &'static str> {
    let offered = owner.offered().ok_or("modern VERSION_1 unavailable")?;
    owner.negotiate(offered, 0).ok_or("modern FEATURES_OK refused")?;
    owner.mask_config_msix().ok_or("modern config vector refused")?;
    if !is_keyboard(owner).ok_or("keyboard capability config unconfirmed")? { return Ok(None); }
    let event_binding = owner.binding(0).ok_or("event queue binding unavailable")?;
    let status_binding = owner.binding(1).ok_or("status queue binding unavailable")?;
    let event_layout = bounded_layout(event_binding).ok_or("event queue exceeds bounded allocation")?;
    let status_layout = bounded_layout(status_binding).ok_or("status queue exceeds bounded allocation")?;
    let dma = Dma {
        events: DmaRegion::allocate(event_layout.bytes()).ok_or("event ring allocation")?,
        status: DmaRegion::allocate(status_layout.bytes()).ok_or("status ring allocation")?,
        buffers: DmaRegion::allocate(event_layout.size() * EVENT_BYTES).ok_or("event buffer allocation")?,
    };
    let event_base = dma.events.virtual_address();
    let status_base = dma.status.virtual_address();
    let ring = event_layout.memory(event_base, event_layout.bytes()).ok_or("event ring extent")?;
    status_layout.memory(status_base, status_layout.bytes()).ok_or("status ring extent")?;
    let mut avail = 0;
    unsafe {
        // No interrupt delivery or EVENT_IDX negotiation. Event queue is
        // fully supplied before DRIVER_OK; status queue remains intentionally
        // empty because the existing seat ABI has no LED-output operation.
        write_volatile((event_base + event_layout.avail()) as *mut u16, 1u16.to_le());
        write_volatile((status_base + status_layout.avail()) as *mut u16, 1u16.to_le());
        for i in 0..event_layout.size() {
            let addr = dma.buffers.physical().checked_add(i * EVENT_BYTES).ok_or("event physical overflow")?;
            let p = event_base + i * DESC_BYTES;
            write_volatile(p as *mut u64, (addr as u64).to_le());
            write_volatile((p+8) as *mut u32, (EVENT_BYTES as u32).to_le());
            write_volatile((p+12) as *mut u16, DESC_WRITE.to_le());
            write_volatile((p+14) as *mut u16, 0);
            ring.publish(&mut avail, 0, i as u16).map_err(|_|"event queue population")?;
        }
    }
    Ok(Some((event_binding,event_layout,status_binding,status_layout,dma,avail)))
}

pub(super) fn claim(dev: PciDevice) -> Result<Option<Device>, &'static str> {
    let owner = Owner::claim(dev, DEVICE_ID, CONFIG_BYTES).map_err(|e|match e {
        ClaimError::Unsupported(reason) => reason, ClaimError::Unconfirmed => "modern PCI command unconfirmed",
    })?;
    if owner.reset_clear(&QUEUES).is_none() { return Err("modern inherited reset or pointer clear unconfirmed"); }
    let (binding, layout, status_binding, status_layout, dma, avail_idx) = match prepare(&owner) {
        Ok(Some(prepared)) => prepared,
        Ok(None) => return if owner.stop(&QUEUES) { Ok(None) } else { Err("non-keyboard reset unconfirmed") },
        Err(reason) => return Err(if owner.stop(&QUEUES) { reason } else { "modern prepublication reset unconfirmed" }),
    };
    let mut device = Device {owner,binding,layout,dma,avail_idx,used_idx:0,keys:Keys::new()};
    // All backing allocations become retained before either queue pointer can
    // reach the device. A partial failure retires both or quarantines all.
    device.dma.publish();
    if device.owner.install(binding, device.dma.events.physical() as u64, layout).is_none()
        || device.owner.install(status_binding, device.dma.status.physical() as u64, status_layout).is_none()
        || !device.owner.enable_master() {
        device.offline("queue publication refused"); return Err("queue publication refused");
    }
    before_notify();
    if device.owner.driver_ready().is_none() || !device.owner.notify(binding) {
        device.offline("DRIVER_OK or initial notification refused"); return Err("DRIVER_OK or initial notification refused");
    }
    crate::serial::write_record(|w| {
        let _ = write!(w,"[VIRTIO-KBD] ready PCI_CFG VERSION_1 eventq={} statusq={} buffers={}B\r\n",layout.size(),status_layout.size(),layout.size()*EVENT_BYTES);
    });
    Ok(Some(device))
}

pub(crate) fn poll() {
    let Some(mut slot) = ACTIVE.try_lock() else { return; };
    let Some(device) = slot.as_mut() else { return; };
    if let Err(reason) = device.drain() {
        if let Some(mut retired) = slot.take() { retired.offline(reason); }
    }
}

impl Device {
    pub(super) fn drain(&mut self) -> Result<(), &'static str> {
        if !self.owner.healthy() { return Err("PCI ownership lost"); }
        let ring = self.layout.memory(self.dma.events.virtual_address(), self.layout.bytes()).ok_or("event ring extent")?;
        let outstanding = usize::from(self.avail_idx.wrapping_sub(self.used_idx));
        if outstanding != self.layout.size() { return Err("event queue accounting"); }
        // Validate an entire observed batch before publishing any consumed
        // descriptor again. Duplicate heads cannot masquerade as another
        // completion in the same used-index window.
        let pending = self.layout.pending(unsafe { ring.used_index() }, self.used_idx, outstanding).map_err(|_|"event used index")?;
        if pending == 0 { return Ok(()); }
        let mut heads = [0u16;MAX_ENTRIES];
        let mut seen = [0u64;MAX_ENTRIES/64];
        let buffer_base = self.dma.buffers.virtual_address();
        for i in 0..pending {
            let entry = unsafe { ring.completion(self.used_idx, outstanding-i) }.map_err(|_|"invalid event completion")?.ok_or("event completion disappeared")?;
            let head = entry.id as usize;
            if head >= self.layout.size() || entry.length != EVENT_BYTES as u32 { return Err("invalid event identity or length"); }
            let bit = 1u64 << (head % 64);
            if seen[head/64] & bit != 0 { return Err("invalid event identity or length"); }
            seen[head/64] |= bit;
            heads[i] = head as u16;
            self.used_idx = self.used_idx.wrapping_add(1);
        }
        if !self.owner.healthy() || !self.owner.ack_isr() { return Err("event completion ownership lost"); }
        // Each validated completed buffer is CPU-owned until its head is
        // reposted. Read one fixed 8-byte record at a time: no 8KiB event
        // scratch array on the kernel stack even for a full native ring.
        for head in heads[..pending].iter().copied() {
            let mut raw = [0u8;EVENT_BYTES];
            for (j, byte) in raw.iter_mut().enumerate() {
                *byte = unsafe { read_volatile((buffer_base + head as usize*EVENT_BYTES + j) as *const u8) };
            }
            self.keys.event(Event::decode(raw), keyboard::push_virtio_scancodes).map_err(|_|"invalid or dropped input frame")?;
        }
        // Repost only observed used descriptors after their data was copied.
        for head in heads[..pending].iter().copied() {
            unsafe {
                core::ptr::write_bytes((buffer_base + head as usize*EVENT_BYTES) as *mut u8, 0, EVENT_BYTES);
                ring.publish(&mut self.avail_idx, self.used_idx, head).map_err(|_|"event republish failed")?;
            }
        }
        before_notify();
        if !self.owner.notify(self.binding) { return Err("event notification refused"); }
        Ok(())
    }

    pub(super) fn offline(&mut self, reason: &str) {
        let stopped = self.owner.stop(&QUEUES);
        if stopped { unsafe { self.dma.retire_after_reset(); } }
        // On unconfirmed quiescence DmaRegion deliberately retains all pages.
        // Reset the software source regardless of whether hardware stopped so
        // a lost keyboard cannot leave another source's modifiers stuck.
        let mut released = 0;
        self.keys.release_all(|events| { released += events.len(); keyboard::push_virtio_scancodes(events); });
        crate::serial::write_record(|w| {
            let _ = write!(w,"[VIRTIO-KBD] offline: {}; DMA {}; released_keys={}\r\n",reason,if stopped {"retired"} else {"quarantined"},released);
        });
    }
}
