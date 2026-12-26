use crate::clock::{self, Deadline};
use crate::drivers::block::{
    self, copy_from_dma_pages, copy_to_dma_pages, BlockDeviceInfo, BlockError, DmaPage,
    BLOCK_DMA_PAGES,
};
use crate::drivers::pci::{self, PciBar};
use crate::hal;
use crate::virtio_split_ring::{before_notify, Layout, Memory, DESC_BYTES};
use crate::memory::pmm::{get_pmm, PhysicalAddress};
use crate::memory::vmm;
use crate::sync::SpinLock;
use core::sync::atomic::{fence, AtomicBool, Ordering};

const VIRTIO_VENDOR_ID: u16 = 0x1AF4;
const VIRTIO_BLK_LEGACY_DEVICE_ID: u16 = 0x1001;
const VIRTIO_BLK_MODERN_DEVICE_ID: u16 = 0x1042;
#[path = "virtio_blk/modern.rs"]
mod modern;
use modern::Modern;
const VD0_NAME: &str = "vd0";
const PAGE_SIZE: usize = 4096;
const SECTOR_SIZE: usize = 512;
const MAX_QUEUE_PAGES: usize = 16;
const VRING_DESC_F_NEXT: u16 = 1;
const VRING_DESC_F_WRITE: u16 = 2;
const VIRTIO_BLK_T_IN: u32 = 0;
const VIRTIO_BLK_T_OUT: u32 = 1;
const VIRTIO_BLK_T_FLUSH: u32 = 4;
const VIRTIO_BLK_F_RO: u32 = 1 << 5;
const VIRTIO_BLK_F_FLUSH: u32 = 1 << 9;
const VIRTIO_BLK_F_CONFIG_WCE: u32 = 1 << 11;

const REG_DEVICE_FEATURES: u16 = 0;
const REG_GUEST_FEATURES: u16 = 4;
const REG_QUEUE_PFN: u16 = 8;
const REG_QUEUE_SIZE: u16 = 12;
const REG_QUEUE_SELECT: u16 = 14;
const REG_QUEUE_NOTIFY: u16 = 16;
const REG_DEVICE_STATUS: u16 = 18;
const REG_CONFIG: u16 = 20;
const REG_CONFIG_WRITEBACK: u16 = REG_CONFIG + 32;

const STATUS_ACKNOWLEDGE: u8 = 1;
const STATUS_DRIVER: u8 = 2;
const STATUS_DRIVER_OK: u8 = 4;
const STATUS_FAILED: u8 = 128;
const TIMEOUT_SPINS: usize = if cfg!(test) { 64 } else { 10_000_000 };
const COMPLETION_TIMEOUT_MS: u64 = 5000;
const CLOCK_POLL_SPINS: usize = 1024;

#[repr(C, packed)]
#[derive(Clone, Copy)]
struct VirtioBlkReq {
    request_type: u32,
    reserved: u32,
    sector: u64,
}

enum Request<'a> {
    Read(&'a mut [u8]),
    Write(&'a [u8]),
    Flush,
}

impl Request<'_> {
    fn len(&self) -> usize {
        match self {
            Self::Read(buf) => buf.len(),
            Self::Write(buf) => buf.len(),
            Self::Flush => 0,
        }
    }
}

enum Transport {
    Legacy(u16),
    Modern(Modern),
}
struct VirtioBlkDevice {
    transport: Transport,
    capacity_sectors: u64,
    readonly: bool,
    flush: bool,
    dma: Option<VirtioBlkDma>,
    avail_idx: u16,
    used_idx: u16,
    failed: bool,
}

struct VirtioBlkDma {
    queue_phys: usize,
    queue_virt: usize,
    layout: Layout,
    meta_phys: usize,
    meta_virt: usize,
    data_pages: [DmaPage; BLOCK_DMA_PAGES],
    data_page_count: usize,
}

impl VirtioBlkDma {
    fn release_after_reset(self) {
        free_queue(self.queue_phys, self.layout.bytes().div_ceil(PAGE_SIZE));
        free_dma_page(DmaPage { phys: self.meta_phys as u64, virt: self.meta_virt });
        for &page in &self.data_pages[..self.data_page_count] {
            free_dma_page(page);
        }
    }
}

// Polling keeps IRQs enabled; no interrupt handler takes this lock.
static VD0: SpinLock<Option<VirtioBlkDevice>> = SpinLock::new(None);
static STARTED: AtomicBool = AtomicBool::new(false);

pub fn init() {
    if STARTED.swap(true, Ordering::AcqRel) { return; }
    let Some(device) = find_virtio_blk() else {
        crate::serial_write("[VIRTIO-BLK] no supported virtio-blk device\r\n");
        return;
    };

    match if device.device_id == VIRTIO_BLK_MODERN_DEVICE_ID { init_modern(device) } else { init_device(device) } {
        Some(vd0) => {
            let capacity = vd0.capacity_sectors;
            let readonly = vd0.readonly;
            let barrier = if vd0.flush {
                block::WriteBarrier::Explicit(vd0_flush)
            } else {
                block::WriteBarrier::Unknown
            };
            *VD0.lock() = Some(vd0);
            block::register_device_with_write_barrier(
                BlockDeviceInfo {
                    name: VD0_NAME,
                    driver: "virtio-blk",
                    block_size: SECTOR_SIZE,
                    blocks: capacity,
                    readonly,
                },
                vd0_read,
                vd0_write,
                barrier,
            );
            crate::serial_write("[VIRTIO-BLK] registered vd0 sectors=");
            write_dec(capacity);
            crate::serial_write(if readonly { " mode=ro\r\n" } else { " mode=rw\r\n" });
        }
        None => crate::serial_write("[VIRTIO-BLK] init failed\r\n"),
    }
}

fn find_virtio_blk() -> Option<pci::PciDevice> {
    // Keep established vd0 selection on transitional/legacy media. Only choose
    // a modern-only function when no legacy candidate exists.
    let (mut legacy, mut modern) = (None, None);
    pci::for_each_device(|dev| {
        if dev.vendor_id == VIRTIO_VENDOR_ID {
            if dev.device_id == VIRTIO_BLK_LEGACY_DEVICE_ID && legacy.is_none() { legacy = Some(dev); }
            if dev.device_id == VIRTIO_BLK_MODERN_DEVICE_ID && modern.is_none() { modern = Some(dev); }
        }
    });
    legacy.or(modern)
}

/// With legacy feature negotiation, accepting FLUSH *without* CONFIG_WCE
/// can enable writeback at DRIVER_OK. Preserve write-through for callers
/// (e.g. DunitFS v2) that rely on the current per-write behavior and never
/// call write_barrier. See VirtIO 1.2, §5.2.5.3 (legacy initialization).
fn negotiate_features(io_base: u16) -> (bool, bool) {
    let offered = inl(io_base + REG_DEVICE_FEATURES);
    let legacy = offered & VIRTIO_BLK_F_RO;
    let flush_features = VIRTIO_BLK_F_FLUSH | VIRTIO_BLK_F_CONFIG_WCE;
    let readonly = legacy != 0;
    if !readonly && offered & flush_features == flush_features {
        outl(io_base + REG_GUEST_FEATURES, legacy | flush_features);
        // The legacy protocol permits this before DRIVER_OK. No disk request
        // has been submitted, so there are no pending writes to flush here.
        outb(io_base + REG_CONFIG_WRITEBACK, 0);
        if inb(io_base + REG_CONFIG_WRITEBACK) == 0 {
            return (false, true);
        }
    }
    outl(io_base + REG_GUEST_FEATURES, legacy);
    (readonly, false)
}

fn init_device(dev: pci::PciDevice) -> Option<VirtioBlkDevice> {
    let io_base = match pci::read_bar_decoded(dev, 0) {
        PciBar::Io(port) => port as u16,
        _ => return None,
    };
    pci::enable_io_bus_master(dev);

    if !reset_device(io_base) { return None; }
    outb(io_base + REG_DEVICE_STATUS, STATUS_ACKNOWLEDGE);
    outb(
        io_base + REG_DEVICE_STATUS,
        STATUS_ACKNOWLEDGE | STATUS_DRIVER,
    );

    let (readonly, flush) = negotiate_features(io_base);

    outw(io_base + REG_QUEUE_SELECT, 0);
    // Tear down any queue the firmware left programmed before sizing our own.
    outl(io_base + REG_QUEUE_PFN, 0);
    let queue_size = inw(io_base + REG_QUEUE_SIZE) as usize;
    let Some(layout) = Layout::new(queue_size).filter(|l| {
        queue_size >= 3 && l.bytes() <= MAX_QUEUE_PAGES * PAGE_SIZE
    }) else {
        crate::serial_write("[VIRTIO-BLK] unsupported queue size=");
        write_dec(queue_size as u64);
        crate::serial_write("\r\n");
        fail_device(io_base);
        return None;
    };
    let capacity_low = inl(io_base + REG_CONFIG) as u64;
    let capacity_high = inl(io_base + REG_CONFIG + 4) as u64;
    let capacity = (capacity_high << 32) | capacity_low;
    if capacity == 0 {
        fail_device(io_base);
        return None;
    }

    let Some(dma) = allocate_dma(layout) else { fail_device(io_base); return None; };
    outl(io_base + REG_QUEUE_PFN, (dma.queue_phys / 4096) as u32);
    outb(io_base + REG_DEVICE_STATUS, STATUS_ACKNOWLEDGE | STATUS_DRIVER | STATUS_DRIVER_OK);
    Some(VirtioBlkDevice {
        transport: Transport::Legacy(io_base), capacity_sectors: capacity,
        readonly, flush, dma: Some(dma), avail_idx: 0, used_idx: 0, failed: false,
    })
}

fn allocate_dma(layout: Layout) -> Option<VirtioBlkDma> {
    let queue_bytes = layout.bytes();
    let (queue_phys, queue_virt) = alloc_contiguous_queue(queue_bytes)?;
    unsafe { core::ptr::write_bytes(queue_virt as *mut u8, 0, queue_bytes); }
    let (meta_phys, meta_virt) = match alloc_frame_pair() {
        Some(frame) => frame,
        None => { free_queue(queue_phys, queue_bytes.div_ceil(PAGE_SIZE)); return None; }
    };
    unsafe { core::ptr::write_bytes(meta_virt as *mut u8, 0, PAGE_SIZE); }
    let data_page_count = layout.size().saturating_sub(2).clamp(1, BLOCK_DMA_PAGES);
    let mut data_pages = [DmaPage::ZERO; BLOCK_DMA_PAGES];
    for index in 0..data_page_count {
        let Some((phys, virt)) = alloc_frame_pair() else {
            for &page in &data_pages[..index] { free_dma_page(page); }
            free_queue(meta_phys, 1);
            free_queue(queue_phys, queue_bytes.div_ceil(PAGE_SIZE));
            return None;
        };
        unsafe { core::ptr::write_bytes(virt as *mut u8, 0, PAGE_SIZE); }
        data_pages[index] = DmaPage { phys: phys as u64, virt };
    }
    Some(VirtioBlkDma { queue_phys, queue_virt, layout, meta_phys, meta_virt, data_pages, data_page_count })
}

fn init_modern(dev: pci::PciDevice) -> Option<VirtioBlkDevice> {
    let mut modern = Modern::claim(dev)?;
    let Some((layout, capacity, readonly, flush)) = modern.prepare() else {
        let _ = modern.stop();
        return None;
    };
    let Some(dma) = allocate_dma(layout) else { let _ = modern.stop(); return None; };
    // Retain every page before the first device-visible physical pointer. An
    // unconfirmed stop deliberately leaks allocated pages, never recycles them.
    if modern.start(&dma, capacity, flush).is_none() {
        if modern.stop() { dma.release_after_reset(); }
        else { crate::serial_write("[VIRTIO-BLK] modern setup unconfirmed; DMA quarantined\r\n"); }
        return None;
    }
    crate::serial_write("[VIRTIO-BLK] modern PCI_CFG transport; VERSION_1; split queue entries=");
    write_dec(layout.size() as u64);
    crate::serial_write(if flush { "; cache=write-through+flush\r\n" } else { "; cache=no negotiated writeback\r\n" });
    Some(VirtioBlkDevice {
        transport: Transport::Modern(modern), capacity_sectors: capacity,
        readonly, flush, dma: Some(dma), avail_idx: 0, used_idx: 0, failed: false,
    })
}

fn vd0_read(lba: u64, buf: &mut [u8]) -> Result<usize, BlockError> {
    transfer_range(lba, Request::Read(buf))
}

fn vd0_write(lba: u64, buf: &[u8]) -> Result<usize, BlockError> {
    transfer_range(lba, Request::Write(buf))
}

fn vd0_flush() -> Result<(), BlockError> {
    with_device(|dev| {
        if dev.readonly || !dev.flush {
            return Err(BlockError::Io);
        }
        // The same lock and queue serialize the flush with reads and writes.
        unsafe { submit(dev, 0, Request::Flush) }
    })
}

fn with_device<T>(op: impl FnOnce(&mut VirtioBlkDevice) -> Result<T, BlockError>) -> Result<T, BlockError> {
    #[cfg(all(feature = "boot-smoke-tests", target_os = "none"))]
    let mut guard = crate::ipc::profile::lock(&VD0, crate::ipc::profile::Kind::VirtioTransfer);
    #[cfg(not(all(feature = "boot-smoke-tests", target_os = "none")))]
    let mut guard = VD0.lock();
    let dev = guard.as_mut().ok_or(BlockError::NotFound)?;
    if dev.failed {
        return Err(BlockError::Io);
    }
    op(dev)
}

fn transfer_range(lba: u64, mut request: Request<'_>) -> Result<usize, BlockError> {
    let length = request.len();
    if length < SECTOR_SIZE || length % SECTOR_SIZE != 0 {
        return Err(BlockError::BufferTooSmall);
    }
    let total_sectors = (length / SECTOR_SIZE) as u64;
    with_device(|dev| {
        if matches!(&request, Request::Write(_)) && dev.readonly {
            return Err(BlockError::Io);
        }
        let end = lba.checked_add(total_sectors).ok_or(BlockError::OutOfRange)?;
        if end > dev.capacity_sectors {
            return Err(BlockError::OutOfRange);
        }

        let max_chunk_bytes = dev.dma.as_ref().ok_or(BlockError::Io)?.data_page_count * PAGE_SIZE;
        let mut done = 0usize;
        while done < length {
            let chunk = (length - done).min(max_chunk_bytes);
            let sector = lba + (done / SECTOR_SIZE) as u64;
            let range = done..done + chunk;
            let part = match &mut request {
                Request::Read(buf) => Request::Read(&mut buf[range]),
                Request::Write(buf) => Request::Write(&buf[range]),
                Request::Flush => unreachable!("range requests carry data"),
            };
            unsafe { submit(dev, sector, part)? };
            done += chunk;
        }
        Ok(length)
    })
}

unsafe fn submit(
    dev: &mut VirtioBlkDevice,
    sector: u64,
    request: Request<'_>,
) -> Result<(), BlockError> {
    if dev.failed { return Err(BlockError::Io); }
    if dev.avail_idx != dev.used_idx {
        offline(dev);
        return Err(BlockError::Io);
    }
    let dma = dev.dma.as_ref().ok_or(BlockError::Io)?;
    let header_ptr = dma.meta_virt as *mut VirtioBlkReq;
    (*header_ptr).request_type = match &request {
        Request::Read(_) => VIRTIO_BLK_T_IN,
        Request::Write(_) => VIRTIO_BLK_T_OUT,
        Request::Flush => VIRTIO_BLK_T_FLUSH,
    };
    (*header_ptr).reserved = 0;
    (*header_ptr).sector = sector;

    let status_virt = dma.meta_virt + 64;
    let status_phys = dma.meta_phys + 64;
    let status_ptr = status_virt as *mut u8;
    core::ptr::write_volatile(status_ptr, 0xFF);

    let chunk = request.len();
    let used_pages = chunk.div_ceil(PAGE_SIZE);
    match &request {
        Request::Write(buf) => copy_to_dma_pages(&dma.data_pages[..used_pages], buf.as_ptr(), chunk),
        Request::Read(_) => {
            for page in &dma.data_pages[..used_pages] {
                core::ptr::write_bytes(page.virt as *mut u8, 0, PAGE_SIZE);
            }
        }
        Request::Flush => {}
    }

    write_desc(
        dma.queue_virt,
        0,
        dma.meta_phys as u64,
        core::mem::size_of::<VirtioBlkReq>() as u32,
        VRING_DESC_F_NEXT,
        1,
    );
    let data_flags = if matches!(&request, Request::Read(_)) {
        VRING_DESC_F_NEXT | VRING_DESC_F_WRITE
    } else {
        VRING_DESC_F_NEXT
    };
    for page_idx in 0..used_pages {
        let page_len = (chunk - page_idx * PAGE_SIZE).min(PAGE_SIZE) as u32;
        write_desc(
            dma.queue_virt,
            1 + page_idx as usize,
            dma.data_pages[page_idx].phys,
            page_len,
            data_flags,
            (2 + page_idx) as u16,
        );
    }
    write_desc(
        dma.queue_virt,
        1 + used_pages,
        status_phys as u64,
        1,
        VRING_DESC_F_WRITE,
        0,
    );

    let Some(ring) = dma.layout.memory(dma.queue_virt, dma.layout.bytes()) else {
        offline(dev);
        return Err(BlockError::Io);
    };
    if ring.publish(&mut dev.avail_idx, dev.used_idx, 0).is_err() {
        offline(dev);
        return Err(BlockError::Io);
    }
    before_notify();
    #[cfg(feature = "boot-smoke-tests")]
    let started = clock::monotonic_ns();
    // Boot I/O can precede HPET initialization. Preserve the bounded spin
    // fallback there and on systems whose only clock depends on interrupts.
    let deadline = clock::is_high_resolution().then(|| Deadline::after_ms(COMPLETION_TIMEOUT_MS));
    match &dev.transport {
        Transport::Legacy(io_base) => outw(*io_base + REG_QUEUE_NOTIFY, 0),
        Transport::Modern(modern) if modern.notify() => (),
        Transport::Modern(_) => { offline(dev); return Err(BlockError::Io); }
    }

    let completed = wait_for_used(ring, dev.used_idx, deadline);
    if completed == dev.used_idx {
        crate::serial_write("[VIRTIO-BLK] completion timeout\r\n");
        #[cfg(feature = "boot-smoke-tests")]
        crate::serial::write_record(|writer| {
            let _ = write!(writer, "[VIRTIO-BLK] wait_ns={} sector={} avail={} used={}\r\n",
                clock::monotonic_ns().saturating_sub(started), sector, dev.avail_idx, dev.used_idx);
        });
        offline(dev);
        return Err(BlockError::Io);
    }
    let entry = if completed == dev.used_idx.wrapping_add(1) {
        ring.completion(dev.used_idx, 1).ok().flatten().filter(|entry| entry.id == 0)
    } else { None };
    let Some(entry) = entry else {
        crate::serial_write("[VIRTIO-BLK] invalid completion\r\n");
        offline(dev);
        return Err(BlockError::Io);
    };
    let status = core::ptr::read_volatile(status_ptr);
    if let Transport::Modern(modern) = &dev.transport {
        let expected = 1 + if matches!(&request, Request::Read(_)) { chunk as u32 } else { 0 };
        // A successful read must account for every data byte and status. Error
        // reports may include less data, but cannot include impossible lengths
        // or a missing/unknown status. Never copy a partial successful read.
        if !modern.completed() || !matches!(status, 0..=2) || entry.length == 0
            || entry.length > expected || (status == 0 && entry.length != expected)
        {
            offline(dev);
            return Err(BlockError::Io);
        }
    }
    dev.used_idx = dev.used_idx.wrapping_add(1);
    if status != 0 { return Err(BlockError::Io); }
    #[cfg(feature = "boot-smoke-tests")]
    {
        let elapsed = clock::monotonic_ns().saturating_sub(started);
        if elapsed >= 2_000_000_000 {
            crate::serial::write_record(|writer| {
                let _ = write!(writer,
                    "[VIRTIO-BLK] slow completion wait_ns={} sector={} used={}\r\n",
                    elapsed, sector, completed);
            });
        }
    }
    if let Request::Read(buf) = request {
        copy_from_dma_pages(&dma.data_pages[..used_pages], buf.as_mut_ptr(), chunk);
    }
    Ok(())
}

unsafe fn wait_for_used(ring: Memory, previous: u16, deadline: Option<Deadline>) -> u16 {
    let mut spins = 0usize;
    loop {
        let observed = ring.used_index();
        if observed != previous {
            return observed;
        }
        spins += 1;
        let expired = match deadline {
            Some(deadline) => spins % CLOCK_POLL_SPINS == 0 && deadline.expired(),
            None => spins == TIMEOUT_SPINS,
        };
        if expired {
            return ring.used_index();
        }
        core::hint::spin_loop();
    }
}

fn write_desc(base: usize, index: usize, addr: u64, len: u32, flags: u16, next: u16) {
    let ptr = base + index * DESC_BYTES;
    unsafe {
        write_u64(ptr, addr);
        write_u32(ptr + 8, len);
        write_u16(ptr + 12, flags);
        write_u16(ptr + 14, next);
    }
}

fn alloc_contiguous_queue(bytes: usize) -> Option<(usize, usize)> {
    let pmm = get_pmm()?;
    let pages = (bytes + 4095) / 4096;
    if pages == 0 || pages > MAX_QUEUE_PAGES {
        return None;
    }

    let limit_32bit = (u32::MAX as usize).saturating_sub(PAGE_SIZE - 1);
    let mut phys = pmm.alloc_contiguous_below(pages, limit_32bit)?.as_usize();
    if phys == 0 {
        // PFN 0 disables the queue. Keep the first run owned while asking for
        // another, then return it; no allocator retry or frame-zero leak.
        let next = pmm.alloc_contiguous_below(pages, limit_32bit);
        free_queue(phys, pages);
        phys = next?.as_usize();
    }
    if phys / PAGE_SIZE > u32::MAX as usize {
        free_queue(phys, pages);
        return None;
    }
    Some((phys, vmm::phys_to_virt(phys)))
}

fn alloc_frame_pair() -> Option<(usize, usize)> {
    let pmm = get_pmm()?;
    let phys = pmm.alloc_frame()?.as_usize();
    Some((phys, vmm::phys_to_virt(phys)))
}

fn free_dma_page(page: DmaPage) {
    if let Some(pmm) = get_pmm() {
        pmm.free_frame(PhysicalAddress::from_usize(page.phys as usize));
    }
}

fn free_queue(phys: usize, pages: usize) {
    if let Some(pmm) = get_pmm() {
        for page in 0..pages {
            pmm.free_frame(PhysicalAddress::from_usize(phys + page * 4096));
        }
    }
}

fn reset_device(io_base: u16) -> bool {
    outb(io_base + REG_DEVICE_STATUS, 0);
    for _ in 0..TIMEOUT_SPINS {
        if inb(io_base + REG_DEVICE_STATUS) == 0 { return true; }
        core::hint::spin_loop();
    }
    false
}

fn offline(dev: &mut VirtioBlkDevice) {
    dev.failed = true;
    let stopped = match &dev.transport {
        Transport::Legacy(io_base) => reset_device(*io_base),
        Transport::Modern(modern) => modern.stop(),
    };
    if stopped {
        fence(Ordering::SeqCst);
        if let Some(dma) = dev.dma.take() {
            dma.release_after_reset();
        }
        crate::serial_write("[VIRTIO-BLK] disk offline; reset complete; DMA released\r\n");
    } else {
        crate::serial_write("[VIRTIO-BLK] disk offline; reset failed; DMA quarantined\r\n");
    }
}

fn fail_device(io_base: u16) {
    let status = inb(io_base + REG_DEVICE_STATUS);
    outb(io_base + REG_DEVICE_STATUS, status | STATUS_FAILED);
}

fn inw(port: u16) -> u16 {
    unsafe { hal::hal_inw(port) }
}

fn inb(port: u16) -> u8 {
    unsafe { hal::hal_inb(port) }
}

fn inl(port: u16) -> u32 {
    unsafe { hal::hal_inl(port) }
}

fn outb(port: u16, value: u8) {
    unsafe { hal::hal_outb(port, value) }
}

fn outw(port: u16, value: u16) {
    unsafe { hal::hal_outw(port, value) }
}

fn outl(port: u16, value: u32) {
    unsafe { hal::hal_outl(port, value) }
}

unsafe fn write_u16(addr: usize, value: u16) {
    core::ptr::write_volatile(addr as *mut u16, value);
}

unsafe fn write_u32(addr: usize, value: u32) {
    core::ptr::write_volatile(addr as *mut u32, value);
}

unsafe fn write_u64(addr: usize, value: u64) {
    core::ptr::write_volatile(addr as *mut u64, value);
}

use crate::serial::write_dec;
