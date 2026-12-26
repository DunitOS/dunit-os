// Polled PCI VirtIO-RNG: transitional 1af4:1005 or modern-only 1af4:1044.
// Modern uses bounded device-local PCI_CFG. No interrupt or app DMA support.
use super::dma::DmaRegion;
use crate::clock::{self, Deadline};
use crate::drivers::pci::{self, PciBar, PciDevice};
use crate::hal;
use crate::sync::SpinLock;
use crate::virtio_split_ring::{before_notify, Layout, DESC_BYTES};
use crate::virtio_modern_pci::{ClaimError, Owner, QueueBinding};
use core::sync::atomic::{compiler_fence, fence, AtomicBool, Ordering};

const VENDOR: u16 = 0x1af4;
const LEGACY_ID: u16 = 0x1005;
const MODERN_ID: u16 = 0x1044;
const MODERN_QUEUES: [u16;1] = [0];
const PCI_IO: u16 = 1;
const PCI_MASTER: u16 = 1 << 2;
const PCI_INTX_DISABLE: u16 = 1 << 10;
const PORT_BYTES: u32 = 0x14;
const REG_DEVICE_FEATURES: u16 = 0x00;
const REG_GUEST_FEATURES: u16 = 0x04;
const REG_QUEUE_PFN: u16 = 0x08;
const REG_QUEUE_SIZE: u16 = 0x0c;
const REG_QUEUE_SELECT: u16 = 0x0e;
const REG_QUEUE_NOTIFY: u16 = 0x10;
const REG_DEVICE_STATUS: u16 = 0x12;

const ACK: u8 = 1;
const DRIVER: u8 = 2;
const DRIVER_OK: u8 = 4;
const NEEDS_RESET: u8 = 64;
const FAILED: u8 = 128;
const DESC_WRITE: u16 = 2;
const MAX_QUEUE_PAGES: usize = 8;
const PAGE_SIZE: usize = 4096;
const MAX_CHUNK: usize = 256;
const TIMEOUT_SPINS: usize = if cfg!(test) { 64 } else { 2_000_000 };
const POLL_SPINS: usize = 1024;
const TIMEOUT_MS: u64 = 500;
// Legacy queue PFNs have 32 bits and represent 4 KiB pages.
const PFN_LIMIT: usize = (u32::MAX as usize + 1) * PAGE_SIZE;

struct Ports {
    device: PciDevice,
    base: u16,
    restore: u16,
}

impl Ports {
    fn claim(device: PciDevice) -> Result<Self, &'static str> {
        if device.vendor_id != VENDOR
            || device.device_id != LEGACY_ID
            || device.header_type & 0x7f != 0
            || !pci::message_interrupts_disabled(device)
        {
            return Err("unsupported transport or firmware interrupts");
        }
        let original = pci::command(device);
        if original == u16::MAX {
            return Err("PCI command unavailable");
        }
        // Never restore inherited bus mastering. The existing x86 PCI
        // owner sizes the BAR only while bus mastering and decoding are off.
        let restore = (original & !PCI_MASTER) | PCI_INTX_DISABLE;
        let mut ports = Self {
            device,
            base: 0,
            restore,
        };
        pci::set_command(device, restore);
        if !ports.command_matches(PCI_INTX_DISABLE, PCI_MASTER) {
            return Err("cannot quiesce inherited PCI DMA");
        }
        let info = pci::read_bar_info(device, 0);
        let PciBar::Io(base) = info.bar else {
            return Err("legacy I/O BAR unavailable");
        };
        if base == 0
            || base > u32::from(u16::MAX) + 1 - PORT_BYTES
            || info.size < u64::from(PORT_BYTES)
        {
            return Err("legacy I/O BAR outside bounds");
        }
        ports.base = base as u16;
        pci::set_command(device, restore | PCI_IO);
        if !ports.command_matches(PCI_IO | PCI_INTX_DISABLE, PCI_MASTER) {
            return Err("PCI I/O enable refused");
        }
        Ok(ports)
    }

    fn command_matches(&self, set: u16, clear: u16) -> bool {
        let c = pci::command(self.device);
        c != u16::MAX && c & set == set && c & clear == 0
    }

    fn bus_master(&self, enabled: bool) -> bool {
        let command = pci::command(self.device);
        if command == u16::MAX {
            return false;
        }
        let master = if enabled { PCI_MASTER } else { 0 };
        pci::set_command(self.device, (command & !PCI_MASTER) | master);
        self.command_matches(PCI_IO | PCI_INTX_DISABLE | master, PCI_MASTER & !master)
    }

    fn read8(&self, reg: u16) -> u8 {
        unsafe { hal::hal_inb(self.base + reg) }
    }
    fn read16(&self, reg: u16) -> u16 {
        unsafe { hal::hal_inw(self.base + reg) }
    }
    fn read32(&self, reg: u16) -> u32 {
        unsafe { hal::hal_inl(self.base + reg) }
    }
    fn write8(&self, reg: u16, value: u8) {
        unsafe { hal::hal_outb(self.base + reg, value) }
    }
    fn write16(&self, reg: u16, value: u16) {
        unsafe { hal::hal_outw(self.base + reg, value) }
    }
    fn write32(&self, reg: u16, value: u32) {
        unsafe { hal::hal_outl(self.base + reg, value) }
    }

    fn status_matches(&self, expected: u8) -> bool {
        // Only legacy status bits we actually wrote, no NEEDS_RESET/FAILED.
        self.read8(REG_DEVICE_STATUS) == expected && expected & (NEEDS_RESET | FAILED) == 0
    }

    fn reset(&self) -> bool {
        self.write8(REG_DEVICE_STATUS, 0);
        for _ in 0..TIMEOUT_SPINS {
            if self.status_matches(0) {
                return true;
            }
            core::hint::spin_loop();
        }
        false
    }

    fn fail(&self) {
        let status = self.read8(REG_DEVICE_STATUS);
        if status != u8::MAX {
            self.write8(REG_DEVICE_STATUS, status | FAILED);
        }
    }

    /// The caller can retire published memory only after both positive
    /// reset readback (including queue address) and bus-master quiescence.
    fn stop(&self) -> bool {
        let dma_stopped = self.bus_master(false);
        let reset = self.reset();
        if !reset {
            return false;
        }
        self.write16(REG_QUEUE_SELECT, 0);
        dma_stopped
            && self.status_matches(0)
            && self.read32(REG_QUEUE_PFN) == 0
            && self.command_matches(PCI_INTX_DISABLE, PCI_MASTER)
    }
}

impl Drop for Ports {
    fn drop(&mut self) {
        // A failed command/readback never causes an inherited DMA enable.
        pci::set_command(self.device, self.restore);
    }
}

struct RngDma {
    queue: DmaRegion,
    data: DmaRegion,
}

impl RngDma {
    fn publish(&mut self) {
        self.queue.publish();
        self.data.publish();
    }
    unsafe fn retire_after_reset(&mut self) {
        // No device ownership remains. Erase the entire private data page.
        let data =
            core::slice::from_raw_parts_mut(self.data.virtual_address() as *mut u8, PAGE_SIZE);
        zeroize(data);
        fence(Ordering::SeqCst);
        self.queue.retire_after_reset();
        self.data.retire_after_reset();
    }
}

enum Transport {
    Legacy(Ports),
    Modern { owner: Owner, binding: QueueBinding },
}
impl Transport {
    fn healthy(&self) -> bool {
        match self { Self::Legacy(p) => p.status_matches(ACK | DRIVER | DRIVER_OK), Self::Modern { owner, .. } => owner.healthy() }
    }
    fn notify(&self) -> bool {
        match self {
            Self::Legacy(p) => { p.write16(REG_QUEUE_NOTIFY, 0); true }
            Self::Modern { owner, binding } => owner.notify(*binding),
        }
    }
    fn completed(&self) -> bool {
        self.healthy() && match self { Self::Legacy(_) => true, Self::Modern { owner, .. } => owner.ack_isr() }
    }
    fn stop(&self) -> bool {
        match self { Self::Legacy(p) => p.stop(), Self::Modern { owner, .. } => owner.stop(&MODERN_QUEUES) }
    }
}

struct VirtioRngDevice {
    transport: Transport,
    dma: Option<RngDma>,
    layout: Layout,
    avail_idx: u16,
    used_idx: u16,
    failed: bool,
}

// Only initialization and synchronous CSPRNG reseeding submit requests.
static RNG0: SpinLock<Option<VirtioRngDevice>> = SpinLock::new(None);
// An unconfirmed startup must not permit another claim of stale DMA.
static STARTED: AtomicBool = AtomicBool::new(false);

pub fn init() {
    if STARTED.swap(true, Ordering::AcqRel) { return; }
    let (mut legacy, mut modern) = (None, None);
    pci::for_each_device(|dev| {
        if dev.vendor_id == VENDOR {
            if dev.device_id == LEGACY_ID && legacy.is_none() { legacy = Some(dev); }
            if dev.device_id == MODERN_ID && modern.is_none() { modern = Some(dev); }
        }
    });
    let Some(dev) = legacy.or(modern) else { return; };
    let mut device = match if dev.device_id == MODERN_ID { init_modern(dev) } else { init_device(dev) } {
        Ok(d) => d,
        Err(reason) => {
            crate::serial_write("[VIRTIO-RNG] init failed: ");
            crate::serial_write(reason);
            crate::serial_write("\r\n");
            return;
        }
    };
    let mut initial = [0u8; crate::entropy::TRUSTED_SEED_BYTES];
    let received = read_up_to(&mut device, &mut initial);
    // Only a complete, healthy delivery may establish crypto readiness.
    // Partial bytes from an incomplete device initialization are not credited.
    let trusted = received == initial.len() && !device.failed;
    if trusted { crate::entropy::accept_virtio_seed(&initial); }
    zeroize(&mut initial);
    if !trusted {
        offline(&mut device, "initial entropy incomplete");
        crate::serial::write_record(|w| {
            let _ = write!(
                w,
                "[VIRTIO-RNG] unavailable initial_bytes={}B\r\n",
                received
            );
        });
        return;
    }
    let size = device.layout.size();
    let bytes = device.layout.bytes();
    *RNG0.lock() = Some(device);
    crate::serial::write_record(|w| {
        let _ = write!(
            w,
            "[VIRTIO-RNG] ready queue_size={} queue_bytes={} seeded={}B\r\n",
            size, bytes, received
        );
    });
}

/// Pull up to out.len() bytes from a healthy, claimed device. No synthetic
/// bytes are returned on failure; a prior successful prefix is preserved.
pub fn try_fill_bytes(out: &mut [u8]) -> usize {
    let mut guard = RNG0.lock();
    guard.as_mut().map_or(0, |dev| read_up_to(dev, out))
}

fn read_up_to(dev: &mut VirtioRngDevice, out: &mut [u8]) -> usize {
    let mut offset = 0;
    while !dev.failed && offset < out.len() {
        let req = (out.len() - offset).min(MAX_CHUNK);
        let got = read_chunk(dev, &mut out[offset..offset + req]);
        if got == 0 {
            break;
        }
        offset += got;
    }
    offset
}

fn init_device(device: PciDevice) -> Result<VirtioRngDevice, &'static str> {
    let ports = Ports::claim(device)?;
    if !ports.reset() {
        return Err("reset timeout");
    }
    ports.write8(REG_DEVICE_STATUS, ACK);
    if !ports.status_matches(ACK) {
        ports.fail();
        return Err("ACK refused");
    }
    ports.write8(REG_DEVICE_STATUS, ACK | DRIVER);
    if !ports.status_matches(ACK | DRIVER) {
        ports.fail();
        return Err("DRIVER refused");
    }
    let offered = ports.read32(REG_DEVICE_FEATURES);
    if offered == u32::MAX {
        ports.fail();
        return Err("features unavailable");
    }
    // No optional legacy feature accepted (indirect/event-index excluded).
    ports.write32(REG_GUEST_FEATURES, 0);
    if ports.read32(REG_GUEST_FEATURES) != 0 {
        ports.fail();
        return Err("legacy features refused");
    }
    ports.write16(REG_QUEUE_SELECT, 0);
    if ports.read32(REG_QUEUE_PFN) != 0 {
        ports.fail();
        return Err("queue not reset");
    }

    let size = usize::from(ports.read16(REG_QUEUE_SIZE));
    // Legacy size is fixed by the device: accept any legal split ring that
    // fits the existing memory budget, including QEMU's 1024 entries/8 pages.
    let Some(layout) = Layout::new(size).filter(|l| l.bytes() <= MAX_QUEUE_PAGES * PAGE_SIZE)
    else {
        ports.fail();
        crate::serial::write_record(|w| {
            let _ = write!(w, "[VIRTIO-RNG] unsupported queue_size={}\r\n", size);
        });
        return Err("queue exceeds bounded allocation");
    };
    let dma = match allocate_dma(layout) { Ok(dma) => dma, Err(reason) => { ports.fail(); return Err(reason); } };
    let pfn = (dma.queue.physical() / PAGE_SIZE) as u32;
    let mut dev = VirtioRngDevice {
        transport: Transport::Legacy(ports), dma: Some(dma), layout,
        avail_idx: 0, used_idx: 0, failed: false,
    };
    // Mark pages published before the device ever sees their address.
    dev.dma.as_mut().unwrap().publish();
    let Transport::Legacy(ports) = &dev.transport else { unreachable!() };
    ports.write32(REG_QUEUE_PFN, pfn);
    if ports.read32(REG_QUEUE_PFN) != pfn || !ports.bus_master(true) {
        offline(&mut dev, "queue publication refused");
        return Err("queue publication refused");
    }
    ports.write8(REG_DEVICE_STATUS, ACK | DRIVER | DRIVER_OK);
    if !ports.status_matches(ACK | DRIVER | DRIVER_OK) {
        offline(&mut dev, "DRIVER_OK refused");
        return Err("DRIVER_OK refused");
    }
    Ok(dev)
}

fn allocate_dma(layout: Layout) -> Result<RngDma, &'static str> {
    let queue = DmaRegion::allocate_below(layout.bytes(), PFN_LIMIT).ok_or("queue allocation")?;
    let data = DmaRegion::allocate(PAGE_SIZE).ok_or("data allocation")?;
    let pfn = u32::try_from(queue.physical() / PAGE_SIZE).map_err(|_| "queue PFN out of range")?;
    if pfn == 0 || queue.physical() % PAGE_SIZE != 0 || layout.memory(queue.virtual_address(), layout.bytes()).is_none() {
        return Err("invalid queue address");
    }
    Ok(RngDma { queue, data })
}

fn init_modern(device: PciDevice) -> Result<VirtioRngDevice, &'static str> {
    // VirtIO entropy has no device-specific configuration; never attempt an
    // access to an optional device-region capability.
    let owner = Owner::claim(device, MODERN_ID, 0).map_err(|e| match e {
        ClaimError::Unsupported(reason) => reason, ClaimError::Unconfirmed => "modern PCI command unconfirmed",
    })?;
    if owner.reset_clear(&MODERN_QUEUES).is_none() { return Err("modern inherited reset or pointer clear unconfirmed"); }
    let prepared = (|| {
        let offered = owner.offered().ok_or("modern VERSION_1 unavailable")?;
        owner.negotiate(offered, 0).ok_or("modern FEATURES_OK refused")?;
        owner.mask_config_msix().ok_or("modern config vector refused")?;
        let binding = owner.binding(0).ok_or("modern queue binding unavailable")?;
        let layout = Layout::new(binding.size).filter(|l| l.bytes() <= MAX_QUEUE_PAGES * PAGE_SIZE)
            .ok_or("modern queue exceeds bounded allocation")?;
        let dma = allocate_dma(layout)?;
        // No interrupts or EVENT_IDX are negotiated; publish suppression
        // before any physical pointer reaches the device.
        unsafe { core::ptr::write_volatile((dma.queue.virtual_address() + layout.avail()) as *mut u16, 1u16.to_le()); }
        Ok((binding,layout,dma))
    })();
    let (binding, layout, dma) = match prepared {
        Ok(v) => v,
        Err(reason) => { return Err(if owner.stop(&MODERN_QUEUES) { reason } else { "modern prepublication reset unconfirmed" }); }
    };
    let mut dev = VirtioRngDevice {
        transport: Transport::Modern { owner, binding }, dma: Some(dma), layout,
        avail_idx: 0, used_idx: 0, failed: false,
    };
    // Both DMA regions remain retained before the first queue address write;
    // partial setup is independently retired or completely quarantined.
    let dma = dev.dma.as_mut().unwrap();
    dma.publish();
    let Transport::Modern { owner, binding } = &dev.transport else { unreachable!() };
    if owner.install(*binding, dma.queue.physical() as u64, layout).is_none() || !owner.enable_master() {
        offline(&mut dev, "modern queue publication refused");
        return Err("modern queue publication refused");
    }
    if owner.driver_ready().is_none() || !owner.healthy() {
        offline(&mut dev, "modern DRIVER_OK refused");
        return Err("modern DRIVER_OK refused");
    }
    crate::serial_write("[VIRTIO-RNG] modern PCI_CFG; VERSION_1; no optional features\r\n");
    Ok(dev)
}

fn read_chunk(dev: &mut VirtioRngDevice, out: &mut [u8]) -> usize {
    let req_len = out.len().min(MAX_CHUNK);
    if req_len == 0 || dev.failed {
        return 0;
    }
    if dev.avail_idx != dev.used_idx || !dev.transport.healthy() {
        offline(dev, "queue or device not ready");
        return 0;
    }
    let Some(dma) = dev.dma.as_ref() else {
        return 0;
    };
    let queue_virt = dma.queue.virtual_address();
    let data_virt = dma.data.virtual_address();
    let data_phys = dma.data.physical();
    let Some(ring) = dev.layout.memory(queue_virt, dev.layout.bytes()) else {
        offline(dev, "ring extent");
        return 0;
    };
    unsafe {
        // Private writable descriptor, one request in flight.
        core::ptr::write_bytes(data_virt as *mut u8, 0, req_len);
        write_desc(queue_virt, 0, data_phys as u64, req_len as u32);
        if ring.publish(&mut dev.avail_idx, dev.used_idx, 0).is_err() {
            offline(dev, "ring publication");
            return 0;
        }
        before_notify();
        if !dev.transport.notify() { offline(dev, "notification refused"); return 0; }
        let deadline = clock::is_high_resolution().then(|| Deadline::after_ms(TIMEOUT_MS));
        let mut spins = 0usize;
        while ring.used_index() == dev.used_idx {
            spins += 1;
            let expired = spins >= TIMEOUT_SPINS
                || (spins % POLL_SPINS == 0 && deadline.is_some_and(|d| d.expired()));
            if expired {
                offline(dev, "completion timeout");
                return 0;
            }
            core::hint::spin_loop();
        }
        let take = match ring.completion(dev.used_idx, 1) {
            Ok(Some(entry))
                if entry.id == 0
                    && entry.length != 0
                    && entry.length as usize <= req_len
                    && dev.transport.completed() =>
            {
                entry.length as usize
            }
            _ => {
                offline(dev, "invalid entropy completion");
                return 0;
            }
        };
        dev.used_idx = dev.used_idx.wrapping_add(1);
        let src = core::slice::from_raw_parts(data_virt as *const u8, take);
        out[..take].copy_from_slice(src);
        zeroize(core::slice::from_raw_parts_mut(
            data_virt as *mut u8,
            req_len,
        ));
        take
    }
}

fn offline(dev: &mut VirtioRngDevice, reason: &str) {
    if dev.failed {
        return;
    }
    dev.failed = true;
    let stopped = dev.transport.stop();
    if let Some(mut dma) = dev.dma.take() {
        if stopped {
            // Complete reset and verified disabled bus mastering required.
            unsafe {
                dma.retire_after_reset();
            }
        }
        // A published region without positive quiescence is quarantined by
        // its Drop, never freed or reused. No DMA memory read after timeout.
        drop(dma);
    }
    crate::serial::write_record(|w| {
        let _ = write!(
            w,
            "[VIRTIO-RNG] device offline: {}; DMA {}\r\n",
            reason,
            if stopped { "retired" } else { "quarantined" }
        );
    });
}

fn zeroize(buf: &mut [u8]) {
    for b in buf {
        unsafe { core::ptr::write_volatile(b, 0) };
    }
    compiler_fence(Ordering::SeqCst);
}

unsafe fn write_desc(base: usize, index: usize, address: u64, len: u32) {
    let ptr = base + index * DESC_BYTES;
    core::ptr::write_volatile(ptr as *mut u64, address.to_le());
    core::ptr::write_volatile((ptr + 8) as *mut u32, len.to_le());
    core::ptr::write_volatile((ptr + 12) as *mut u16, DESC_WRITE.to_le());
    core::ptr::write_volatile((ptr + 14) as *mut u16, 0);
}
