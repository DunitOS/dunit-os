//! Modern PCI VirtIO-GPU 2D display driver (`0x1AF4:0x1050`).
//!
//! Uses VirtIO 1.0+ PCI capabilities (`COMMON_CFG`, `NOTIFY_CFG`, `ISR_CFG`),
//! sets up `controlq` (0) and `cursorq` (1) with quarantined DMA backing,
//! and exposes a RAM-backed scanout flushed via `TRANSFER_TO_HOST_2D` +
//! `RESOURCE_FLUSH` for dirty rectangles.

use super::{DisplayError, Framebuffer, Mode};
use crate::drivers::pci::{self, PciBar, PciDevice};
use crate::memory::pmm::{get_pmm, PhysicalAddress};
use crate::memory::vmm;
use core::sync::atomic::{fence, Ordering};

const VIRTIO_VENDOR_ID: u16 = 0x1AF4;
const VIRTIO_GPU_DEVICE_ID: u16 = 0x1050;

const PCI_CAP_ID_VNDR: u8 = 0x09;
const VIRTIO_PCI_CAP_COMMON_CFG: u8 = 1;
const VIRTIO_PCI_CAP_NOTIFY_CFG: u8 = 2;
const VIRTIO_PCI_CAP_ISR_CFG: u8 = 3;

const COMMON_DEVICE_FEATURE_SELECT: usize = 0x00;
const COMMON_DEVICE_FEATURE: usize = 0x04;
const COMMON_DRIVER_FEATURE_SELECT: usize = 0x08;
const COMMON_DRIVER_FEATURE: usize = 0x0C;
const COMMON_MSIX_CONFIG: usize = 0x10;
const COMMON_NUM_QUEUES: usize = 0x12;
const COMMON_DEVICE_STATUS: usize = 0x14;
const COMMON_QUEUE_SELECT: usize = 0x16;
const COMMON_QUEUE_SIZE: usize = 0x18;
const COMMON_QUEUE_MSIX_VECTOR: usize = 0x1A;
const COMMON_QUEUE_ENABLE: usize = 0x1C;
const COMMON_QUEUE_NOTIFY_OFF: usize = 0x1E;
const COMMON_QUEUE_DESC_LO: usize = 0x20;
const COMMON_QUEUE_DESC_HI: usize = 0x24;
const COMMON_QUEUE_DRIVER_LO: usize = 0x28;
const COMMON_QUEUE_DRIVER_HI: usize = 0x2C;
const COMMON_QUEUE_DEVICE_LO: usize = 0x30;
const COMMON_QUEUE_DEVICE_HI: usize = 0x34;

const STATUS_ACKNOWLEDGE: u8 = 0x01;
const STATUS_DRIVER: u8 = 0x02;
const STATUS_DRIVER_OK: u8 = 0x04;
const STATUS_FEATURES_OK: u8 = 0x08;
const STATUS_FAILED: u8 = 0x80;

const VIRTIO_F_VERSION_1_HI: u32 = 1 << 0; // feature bit 32
const VRING_DESC_F_NEXT: u16 = 1;
const VRING_DESC_F_WRITE: u16 = 2;
const VRING_DESC_SIZE: usize = 16;
const MAX_QUEUE_SIZE: usize = 64;
const QUEUE_PAGES: usize = 2;
const TIMEOUT_SPINS: usize = 10_000_000;

const VIRTIO_GPU_CMD_GET_DISPLAY_INFO: u32 = 0x0100;
const VIRTIO_GPU_CMD_RESOURCE_CREATE_2D: u32 = 0x0101;
const VIRTIO_GPU_CMD_RESOURCE_UNREF: u32 = 0x0102;
const VIRTIO_GPU_CMD_SET_SCANOUT: u32 = 0x0103;
const VIRTIO_GPU_CMD_RESOURCE_FLUSH: u32 = 0x0104;
const VIRTIO_GPU_CMD_TRANSFER_TO_HOST_2D: u32 = 0x0105;
const VIRTIO_GPU_CMD_RESOURCE_ATTACH_BACKING: u32 = 0x0106;
const VIRTIO_GPU_CMD_UPDATE_CURSOR: u32 = 0x0300;
const VIRTIO_GPU_CMD_MOVE_CURSOR: u32 = 0x0301;
const VIRTIO_GPU_RESP_OK_NODATA: u32 = 0x1100;
const VIRTIO_GPU_RESP_OK_DISPLAY_INFO: u32 = 0x1101;

const VIRTIO_GPU_FORMAT_B8G8R8A8_UNORM: u32 = 1;
const VIRTIO_GPU_FORMAT_B8G8R8X8_UNORM: u32 = 2;
const CURSOR_DIM: u32 = 64;
const MAX_SHARED_SLOTS: usize = 3;
const BACKING_DMA_PAGES: usize = 24;
const CURSOR_DMA_PAGES: usize = 4;
const MAX_SCANOUTS: usize = 16;
const DEFAULT_MAX_W: u32 = 1920;
const DEFAULT_MAX_H: u32 = 1080;
const ABS_MAX_W: u32 = 3072;
const ABS_MAX_H: u32 = 1920;

const CANDIDATE_MODES: &[(u32, u32)] = &[
    (1024, 768),
    (1280, 720),
    (1280, 800),
    (1366, 768),
    (1600, 900),
    (1920, 1080),
    (2560, 1440),
    (2560, 1600),
];

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CtrlHdr {
    cmd_type: u32,
    flags: u32,
    fence_id: u64,
    ctx_id: u32,
    ring_idx: u8,
    padding: [u8; 3],
}

impl CtrlHdr {
    const fn new(cmd_type: u32) -> Self {
        Self {
            cmd_type,
            flags: 0,
            fence_id: 0,
            ctx_id: 0,
            ring_idx: 0,
            padding: [0; 3],
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct GpuRect {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct DisplayOne {
    r: GpuRect,
    enabled: u32,
    flags: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct RespDisplayInfo {
    hdr: CtrlHdr,
    pmodes: [DisplayOne; MAX_SCANOUTS],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CmdResourceCreate2d {
    hdr: CtrlHdr,
    resource_id: u32,
    format: u32,
    width: u32,
    height: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CmdResourceUnref {
    hdr: CtrlHdr,
    resource_id: u32,
    padding: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CmdSetScanout {
    hdr: CtrlHdr,
    r: GpuRect,
    scanout_id: u32,
    resource_id: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CmdResourceFlush {
    hdr: CtrlHdr,
    r: GpuRect,
    resource_id: u32,
    padding: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CmdTransferToHost2d {
    hdr: CtrlHdr,
    r: GpuRect,
    offset: u64,
    resource_id: u32,
    padding: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CmdResourceAttachBacking {
    hdr: CtrlHdr,
    resource_id: u32,
    nr_entries: u32,
    addr: u64,
    length: u32,
    padding: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CmdAttachHdr {
    hdr: CtrlHdr,
    resource_id: u32,
    nr_entries: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct MemEntry {
    addr: u64,
    length: u32,
    padding: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CursorPos {
    scanout_id: u32,
    x: u32,
    y: u32,
    padding: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CmdUpdateCursor {
    hdr: CtrlHdr,
    pos: CursorPos,
    resource_id: u32,
    hot_x: u32,
    hot_y: u32,
    padding: u32,
}

#[derive(Clone, Copy)]
struct SharedSlot {
    resource_id: u32,
    shared_id: u64,
    width: u32,
    height: u32,
}

struct MmioSlice {
    base: usize,
    length: usize,
    published: bool,
}

impl MmioSlice {
    fn map(phys: usize, length: usize) -> Option<Self> {
        let base = vmm::map_mmio_region(phys, length)?;
        Some(Self {
            base,
            length,
            published: false,
        })
    }

    fn publish(&mut self) {
        self.published = true;
    }

    fn read_u8(&self, offset: usize) -> u8 {
        unsafe { core::ptr::read_volatile((self.base + offset) as *const u8) }
    }

    fn write_u8(&self, offset: usize, value: u8) {
        unsafe { core::ptr::write_volatile((self.base + offset) as *mut u8, value) }
    }

    fn read_u16(&self, offset: usize) -> u16 {
        unsafe { core::ptr::read_volatile((self.base + offset) as *const u16) }
    }

    fn write_u16(&self, offset: usize, value: u16) {
        unsafe { core::ptr::write_volatile((self.base + offset) as *mut u16, value) }
    }

    fn read_u32(&self, offset: usize) -> u32 {
        unsafe { core::ptr::read_volatile((self.base + offset) as *const u32) }
    }

    fn write_u32(&self, offset: usize, value: u32) {
        unsafe { core::ptr::write_volatile((self.base + offset) as *mut u32, value) }
    }

    fn write_u64_split(&self, offset_lo: usize, offset_hi: usize, value: u64) {
        self.write_u32(offset_lo, value as u32);
        self.write_u32(offset_hi, (value >> 32) as u32);
    }
}

impl Drop for MmioSlice {
    fn drop(&mut self) {
        if !self.published {
            let _ = vmm::unmap_mmio_region(self.base, self.length);
        }
    }
}

struct DmaRegion {
    phys: usize,
    virt: usize,
    pages: usize,
    published: bool,
}

impl DmaRegion {
    fn allocate(pages: usize) -> Option<Self> {
        if pages == 0 {
            return None;
        }
        let phys = get_pmm()?.alloc_contiguous(pages)?.as_usize();
        if phys == 0 {
            for page in 0..pages {
                if let Some(pmm) = get_pmm() {
                    pmm.free_frame(PhysicalAddress::from_usize(phys + page * 4096));
                }
            }
            return None;
        }
        let virt = vmm::phys_to_virt(phys);
        unsafe {
            core::ptr::write_bytes(virt as *mut u8, 0, pages * 4096);
        }
        Some(Self {
            phys,
            virt,
            pages,
            published: false,
        })
    }

    fn publish(&mut self) {
        fence(Ordering::SeqCst);
        self.published = true;
    }
}

impl Drop for DmaRegion {
    fn drop(&mut self) {
        if self.published {
            return;
        }
        if let Some(pmm) = get_pmm() {
            for page in 0..self.pages {
                pmm.free_frame(PhysicalAddress::from_usize(self.phys + page * 4096));
            }
        }
    }
}

struct Virtq {
    index: u16,
    size: usize,
    dma: DmaRegion,
    notify_offset: usize,
    avail_idx: u16,
    used_idx: u16,
}

impl Virtq {
    fn desc_virt(&self) -> usize {
        self.dma.virt
    }

    fn avail_virt(&self) -> usize {
        self.dma.virt + self.size * VRING_DESC_SIZE
    }

    fn used_virt(&self) -> usize {
        self.dma.virt + 4096
    }

    fn desc_phys(&self) -> u64 {
        self.dma.phys as u64
    }

    fn avail_phys(&self) -> u64 {
        (self.dma.phys + self.size * VRING_DESC_SIZE) as u64
    }

    fn used_phys(&self) -> u64 {
        (self.dma.phys + 4096) as u64
    }

    fn publish(&mut self) {
        self.dma.publish();
    }
}

struct PciCapRegion {
    bar: u8,
    offset: u32,
    length: u32,
    notify_off_multiplier: u32,
}

struct VirtioCaps {
    common: PciCapRegion,
    notify: PciCapRegion,
    isr: Option<PciCapRegion>,
}

pub struct VirtioGpu {
    common: MmioSlice,
    notify: MmioSlice,
    _isr: Option<MmioSlice>,
    queues: [Virtq; 2],
    cmd_dma: DmaRegion,
    fb_dma: DmaRegion,
    cursor_dma: DmaRegion,
    backing_dma: DmaRegion,
    budget_px: u32,
    cur_w: u32,
    cur_h: u32,
    max_w: u32,
    max_h: u32,
    kernel_resource_id: u32,
    active_resource_id: u32,
    next_resource_id: u32,
    cursor_resource_id: u32,
    cursor_hot_x: u32,
    cursor_hot_y: u32,
    shared_slots: alloc::vec::Vec<SharedSlot>,
    fence_seq: u64,
    completed_fence: u64,
    failed: bool,
}

impl VirtioGpu {
    pub(super) fn detect(boot: Framebuffer) -> Option<Self> {
        let mut candidate: Option<PciDevice> = None;
        pci::for_each_device(|dev| {
            if candidate.is_none()
                && dev.vendor_id == VIRTIO_VENDOR_ID
                && dev.device_id == VIRTIO_GPU_DEVICE_ID
            {
                candidate = Some(dev);
            }
        });
        let dev = candidate?;
        let caps = parse_virtio_caps(dev)?;
        let mut common = map_cap_slice(dev, &caps.common)?;
        let mut notify = map_cap_slice(dev, &caps.notify)?;
        let mut isr = caps.isr.as_ref().and_then(|c| map_cap_slice(dev, c));
        if common.length < 0x38 {
            return None;
        }

        pci::enable_mmio_bus_master(dev);

        if !reset_device(&common) {
            return None;
        }
        common.write_u8(COMMON_DEVICE_STATUS, STATUS_ACKNOWLEDGE);
        common.write_u8(COMMON_DEVICE_STATUS, STATUS_ACKNOWLEDGE | STATUS_DRIVER);

        common.write_u32(COMMON_DEVICE_FEATURE_SELECT, 1);
        let feat_hi = common.read_u32(COMMON_DEVICE_FEATURE);
        if (feat_hi & VIRTIO_F_VERSION_1_HI) == 0 {
            fail_device(&common);
            return None;
        }

        common.write_u32(COMMON_DRIVER_FEATURE_SELECT, 0);
        common.write_u32(COMMON_DRIVER_FEATURE, 0);
        common.write_u32(COMMON_DRIVER_FEATURE_SELECT, 1);
        common.write_u32(COMMON_DRIVER_FEATURE, VIRTIO_F_VERSION_1_HI);

        common.write_u8(
            COMMON_DEVICE_STATUS,
            STATUS_ACKNOWLEDGE | STATUS_DRIVER | STATUS_FEATURES_OK,
        );
        if (common.read_u8(COMMON_DEVICE_STATUS) & STATUS_FEATURES_OK) == 0 {
            fail_device(&common);
            return None;
        }
        common.write_u16(COMMON_MSIX_CONFIG, 0xFFFF);

        if common.read_u16(COMMON_NUM_QUEUES) < 2 {
            fail_device(&common);
            return None;
        }

        let controlq = setup_queue(&common, &notify, caps.notify.notify_off_multiplier, 0)?;
        let cursorq = setup_queue(&common, &notify, caps.notify.notify_off_multiplier, 1)?;
        let cmd_dma = DmaRegion::allocate(1)?;
        let cursor_dma = DmaRegion::allocate(CURSOR_DMA_PAGES)?;
        let backing_dma = DmaRegion::allocate(BACKING_DMA_PAGES)?;

        // Target up to 1920x1080 (or boot dimensions if larger) for modesets.
        let target_px = (boot.width as u64 * boot.height as u64)
            .max(DEFAULT_MAX_W as u64 * DEFAULT_MAX_H as u64);
        let target_bytes = (target_px as usize).saturating_mul(4);
        let target_pages = (target_bytes + 4095) / 4096;
        let (fb_dma, budget_px) = if let Some(region) = DmaRegion::allocate(target_pages) {
            (region, target_px.min(u32::MAX as u64) as u32)
        } else {
            let boot_px = (boot.width as u64 * boot.height as u64).max(1);
            let boot_pages = ((boot_px as usize).saturating_mul(4) + 4095) / 4096;
            let region = DmaRegion::allocate(boot_pages)?;
            (region, boot_px.min(u32::MAX as u64) as u32)
        };

        common.write_u8(
            COMMON_DEVICE_STATUS,
            STATUS_ACKNOWLEDGE | STATUS_DRIVER | STATUS_FEATURES_OK | STATUS_DRIVER_OK,
        );

        common.publish();
        notify.publish();
        if let Some(ref mut slice) = isr {
            slice.publish();
        }

        let mut gpu = Self {
            common,
            notify,
            _isr: isr,
            queues: [controlq, cursorq],
            cmd_dma,
            fb_dma,
            cursor_dma,
            backing_dma,
            budget_px,
            cur_w: boot.width,
            cur_h: boot.height,
            max_w: boot.width.max(DEFAULT_MAX_W).min(ABS_MAX_W),
            max_h: boot.height.max(DEFAULT_MAX_H).min(ABS_MAX_H),
            kernel_resource_id: 1,
            active_resource_id: 1,
            next_resource_id: 2,
            cursor_resource_id: 0,
            cursor_hot_x: 0,
            cursor_hot_y: 0,
            shared_slots: alloc::vec::Vec::new(),
            fence_seq: 0,
            completed_fence: 0,
            failed: false,
        };
        gpu.queues[0].publish();
        gpu.queues[1].publish();
        gpu.cmd_dma.publish();
        gpu.fb_dma.publish();
        gpu.cursor_dma.publish();
        gpu.backing_dma.publish();

        if let Some(info) = gpu.get_display_info() {
            if info.enabled != 0 && info.r.width > 0 && info.r.height > 0 {
                gpu.max_w = gpu.max_w.max(info.r.width).min(ABS_MAX_W);
                gpu.max_h = gpu.max_h.max(info.r.height).min(ABS_MAX_H);
                if !gpu.accepts(gpu.cur_w, gpu.cur_h) && gpu.accepts(info.r.width, info.r.height) {
                    gpu.cur_w = info.r.width;
                    gpu.cur_h = info.r.height;
                }
            }
        }

        if !gpu.accepts(gpu.cur_w, gpu.cur_h) {
            gpu.quarantine();
            return None;
        }

        gpu.copy_boot_pixels(boot);
        if gpu.activate_scanout(gpu.active_resource_id, gpu.cur_w, gpu.cur_h).is_err() {
            gpu.quarantine();
            return None;
        }

        Some(gpu)
    }

    fn accepts(&self, w: u32, h: u32) -> bool {
        w != 0
            && h != 0
            && w <= self.max_w
            && h <= self.max_h
            && (w as u64) * (h as u64) <= self.budget_px as u64
    }

    pub fn query_modes(&self, out: &mut [Mode]) -> usize {
        let mut n = 0;
        for &(w, h) in CANDIDATE_MODES.iter() {
            if n >= out.len() {
                break;
            }
            if self.accepts(w, h) {
                out[n] = Mode {
                    width: w,
                    height: h,
                };
                n += 1;
            }
        }
        if n == 0 && !out.is_empty() && self.accepts(self.cur_w, self.cur_h) {
            out[0] = Mode {
                width: self.cur_w,
                height: self.cur_h,
            };
            n = 1;
        }
        n
    }

    pub(super) fn current_framebuffer(&self) -> Framebuffer {
        Framebuffer {
            address: self.fb_dma.virt,
            width: self.cur_w,
            height: self.cur_h,
            pitch: self.cur_w * 4,
        }
    }

    pub fn set_mode(&mut self, width: u32, height: u32) -> Result<(), DisplayError> {
        if self.failed {
            return Err(DisplayError::DeviceLost);
        }
        if !self.accepts(width, height) {
            return Err(DisplayError::InvalidMode);
        }
        if width == self.cur_w && height == self.cur_h {
            return Ok(());
        }

        let new_bytes = (width as usize) * (height as usize) * 4;
        unsafe {
            core::ptr::write_bytes(self.fb_dma.virt as *mut u8, 0, new_bytes);
        }

        let new_id = self.next_resource_id;
        self.next_resource_id = self.next_resource_id.wrapping_add(1).max(1);
        let old_id = self.kernel_resource_id;

        if self.activate_scanout(new_id, width, height).is_err() {
            self.quarantine();
            return Err(DisplayError::DeviceLost);
        }
        self.kernel_resource_id = new_id;
        self.active_resource_id = new_id;
        self.cur_w = width;
        self.cur_h = height;

        // Clean up the retired host resource after the new scanout is live.
        let unref = CmdResourceUnref {
            hdr: CtrlHdr::new(VIRTIO_GPU_CMD_RESOURCE_UNREF),
            resource_id: old_id,
            padding: 0,
        };
        let _ = self.submit_nodata(&unref);
        Ok(())
    }

    pub fn release_shared_slots(&mut self) -> alloc::vec::Vec<u64> {
        let mut retired = alloc::vec::Vec::new();
        if self.active_resource_id != self.kernel_resource_id && !self.failed {
            let full = GpuRect {
                x: 0,
                y: 0,
                width: self.cur_w,
                height: self.cur_h,
            };
            let scanout = CmdSetScanout {
                hdr: CtrlHdr::new(VIRTIO_GPU_CMD_SET_SCANOUT),
                r: full,
                scanout_id: 0,
                resource_id: self.kernel_resource_id,
            };
            let _ = self.submit_nodata(&scanout);
            self.active_resource_id = self.kernel_resource_id;
        }
        for slot in core::mem::take(&mut self.shared_slots) {
            if !self.failed {
                let unref = CmdResourceUnref {
                    hdr: CtrlHdr::new(VIRTIO_GPU_CMD_RESOURCE_UNREF),
                    resource_id: slot.resource_id,
                    padding: 0,
                };
                let _ = self.submit_nodata(&unref);
            }
            retired.push(slot.shared_id);
        }
        retired
    }

    pub fn present(&mut self, rect: Option<(u32, u32, u32, u32)>) -> Result<(), DisplayError> {
        if self.failed {
            return Err(DisplayError::DeviceLost);
        }
        if self.active_resource_id != self.kernel_resource_id {
            let full = GpuRect {
                x: 0,
                y: 0,
                width: self.cur_w,
                height: self.cur_h,
            };
            let scanout = CmdSetScanout {
                hdr: CtrlHdr::new(VIRTIO_GPU_CMD_SET_SCANOUT),
                r: full,
                scanout_id: 0,
                resource_id: self.kernel_resource_id,
            };
            if self.submit_nodata(&scanout).is_err() {
                self.quarantine();
                return Err(DisplayError::DeviceLost);
            }
            self.active_resource_id = self.kernel_resource_id;
        }
        let (x, y, w, h) = match rect {
            Some((rx, ry, rw, rh)) => {
                let cx = rx.min(self.cur_w);
                let cy = ry.min(self.cur_h);
                let cw = rw.min(self.cur_w.saturating_sub(cx));
                let ch = rh.min(self.cur_h.saturating_sub(cy));
                if cw == 0 || ch == 0 {
                    return Ok(());
                }
                (cx, cy, cw, ch)
            }
            None => (0, 0, self.cur_w, self.cur_h),
        };
        let r = GpuRect {
            x,
            y,
            width: w,
            height: h,
        };
        let offset = ((y as u64) * (self.cur_w as u64) + (x as u64)) * 4;
        let transfer = CmdTransferToHost2d {
            hdr: CtrlHdr::new(VIRTIO_GPU_CMD_TRANSFER_TO_HOST_2D),
            r,
            offset,
            resource_id: self.kernel_resource_id,
            padding: 0,
        };
        if self.submit_nodata(&transfer).is_err() {
            self.quarantine();
            return Err(DisplayError::DeviceLost);
        }
        let flush = CmdResourceFlush {
            hdr: CtrlHdr::new(VIRTIO_GPU_CMD_RESOURCE_FLUSH),
            r,
            resource_id: self.kernel_resource_id,
            padding: 0,
        };
        if self.submit_nodata(&flush).is_err() {
            self.quarantine();
            return Err(DisplayError::DeviceLost);
        }
        Ok(())
    }

    pub fn set_cursor(
        &mut self,
        pixels: &[u32],
        width: u32,
        height: u32,
        hot_x: i32,
        hot_y: i32,
    ) -> Result<(), DisplayError> {
        if self.failed {
            return Err(DisplayError::DeviceLost);
        }
        if width == 0 || height == 0 || pixels.is_empty() {
            self.cursor_hot_x = 0;
            self.cursor_hot_y = 0;
            if self.cursor_resource_id != 0 {
                let cmd = CmdUpdateCursor {
                    hdr: CtrlHdr::new(VIRTIO_GPU_CMD_UPDATE_CURSOR),
                    pos: CursorPos::default(),
                    resource_id: 0,
                    hot_x: 0,
                    hot_y: 0,
                    padding: 0,
                };
                self.submit_cursor_cmd(&cmd)?;
            }
            return Ok(());
        }
        if width > CURSOR_DIM || height > CURSOR_DIM || pixels.len() < (width as usize) * (height as usize) {
            return Err(DisplayError::InvalidMode);
        }
        if self.cursor_resource_id == 0 {
            let rid = self.next_resource_id;
            self.next_resource_id = self.next_resource_id.wrapping_add(1).max(1);
            let create = CmdResourceCreate2d {
                hdr: CtrlHdr::new(VIRTIO_GPU_CMD_RESOURCE_CREATE_2D),
                resource_id: rid,
                format: VIRTIO_GPU_FORMAT_B8G8R8A8_UNORM,
                width: CURSOR_DIM,
                height: CURSOR_DIM,
            };
            self.submit_nodata(&create)?;
            let attach = CmdResourceAttachBacking {
                hdr: CtrlHdr::new(VIRTIO_GPU_CMD_RESOURCE_ATTACH_BACKING),
                resource_id: rid,
                nr_entries: 1,
                addr: self.cursor_dma.phys as u64,
                length: CURSOR_DIM * CURSOR_DIM * 4,
                padding: 0,
            };
            self.submit_nodata(&attach)?;
            self.cursor_resource_id = rid;
        }
        unsafe {
            core::ptr::write_bytes(self.cursor_dma.virt as *mut u8, 0, (CURSOR_DIM * CURSOR_DIM * 4) as usize);
            let dst = self.cursor_dma.virt as *mut u32;
            for row in 0..height as usize {
                let src_off = row * width as usize;
                let dst_off = row * CURSOR_DIM as usize;
                for col in 0..width as usize {
                    core::ptr::write_volatile(dst.add(dst_off + col), pixels[src_off + col]);
                }
            }
        }
        let full = GpuRect {
            x: 0,
            y: 0,
            width: CURSOR_DIM,
            height: CURSOR_DIM,
        };
        let transfer = CmdTransferToHost2d {
            hdr: CtrlHdr::new(VIRTIO_GPU_CMD_TRANSFER_TO_HOST_2D),
            r: full,
            offset: 0,
            resource_id: self.cursor_resource_id,
            padding: 0,
        };
        self.submit_nodata(&transfer)?;
        self.cursor_hot_x = hot_x.clamp(0, CURSOR_DIM as i32 - 1) as u32;
        self.cursor_hot_y = hot_y.clamp(0, CURSOR_DIM as i32 - 1) as u32;
        let cmd = CmdUpdateCursor {
            hdr: CtrlHdr::new(VIRTIO_GPU_CMD_UPDATE_CURSOR),
            pos: CursorPos::default(),
            resource_id: self.cursor_resource_id,
            hot_x: self.cursor_hot_x,
            hot_y: self.cursor_hot_y,
            padding: 0,
        };
        self.submit_cursor_cmd(&cmd)
    }

    pub fn move_cursor(&mut self, x: i32, y: i32, visible: bool) -> Result<(), DisplayError> {
        if self.failed {
            return Err(DisplayError::DeviceLost);
        }
        let resource_id = if visible { self.cursor_resource_id } else { 0 };
        let cmd = CmdUpdateCursor {
            hdr: CtrlHdr::new(VIRTIO_GPU_CMD_MOVE_CURSOR),
            pos: CursorPos {
                scanout_id: 0,
                x: x.clamp(0, self.cur_w as i32) as u32,
                y: y.clamp(0, self.cur_h as i32) as u32,
                padding: 0,
            },
            resource_id,
            hot_x: self.cursor_hot_x,
            hot_y: self.cursor_hot_y,
            padding: 0,
        };
        self.submit_cursor_cmd(&cmd)
    }

    /// Zero-copy present from a pinned `SharedFrames` backing.
    /// Returns `(fence_seq, keep_pin, evicted_shared_ids)`.
    pub fn present_shared(
        &mut self,
        shared_id: u64,
        pages: &[usize],
        width: u32,
        height: u32,
        rects: &[(u32, u32, u32, u32)],
    ) -> Result<(u64, bool, alloc::vec::Vec<u64>), DisplayError> {
        if self.failed {
            return Err(DisplayError::DeviceLost);
        }
        if width != self.cur_w || height != self.cur_h {
            return Err(DisplayError::InvalidMode);
        }
        let needed_bytes = (width as usize)
            .checked_mul(height as usize)
            .and_then(|px| px.checked_mul(4))
            .ok_or(DisplayError::InvalidMode)?;
        if pages.len() * 4096 < needed_bytes {
            return Err(DisplayError::InvalidMode);
        }

        let mut evicted = alloc::vec::Vec::new();
        let (res_id, keep_pin) = if let Some(pos) = self
            .shared_slots
            .iter()
            .position(|s| s.shared_id == shared_id && s.width == width && s.height == height)
        {
            let slot = self.shared_slots.remove(pos);
            self.shared_slots.push(slot);
            (slot.resource_id, false)
        } else {
            if self.shared_slots.len() >= MAX_SHARED_SLOTS {
                let old = self.shared_slots.remove(0);
                if self.active_resource_id == old.resource_id {
                    let full = GpuRect {
                        x: 0,
                        y: 0,
                        width: self.cur_w,
                        height: self.cur_h,
                    };
                    let scanout = CmdSetScanout {
                        hdr: CtrlHdr::new(VIRTIO_GPU_CMD_SET_SCANOUT),
                        r: full,
                        scanout_id: 0,
                        resource_id: self.kernel_resource_id,
                    };
                    let _ = self.submit_nodata(&scanout);
                    self.active_resource_id = self.kernel_resource_id;
                }
                let unref = CmdResourceUnref {
                    hdr: CtrlHdr::new(VIRTIO_GPU_CMD_RESOURCE_UNREF),
                    resource_id: old.resource_id,
                    padding: 0,
                };
                let _ = self.submit_nodata(&unref);
                evicted.push(old.shared_id);
            }
            let rid = self.next_resource_id;
            self.next_resource_id = self.next_resource_id.wrapping_add(1).max(1);
            let create = CmdResourceCreate2d {
                hdr: CtrlHdr::new(VIRTIO_GPU_CMD_RESOURCE_CREATE_2D),
                resource_id: rid,
                format: VIRTIO_GPU_FORMAT_B8G8R8X8_UNORM,
                width,
                height,
            };
            if self.submit_nodata(&create).is_err() {
                self.quarantine();
                return Err(DisplayError::DeviceLost);
            }
            if self
                .submit_attach_backing_pages(rid, pages, needed_bytes)
                .is_err()
            {
                let unref = CmdResourceUnref {
                    hdr: CtrlHdr::new(VIRTIO_GPU_CMD_RESOURCE_UNREF),
                    resource_id: rid,
                    padding: 0,
                };
                let _ = self.submit_nodata(&unref);
                return Err(DisplayError::Io);
            }
            self.shared_slots.push(SharedSlot {
                resource_id: rid,
                shared_id,
                width,
                height,
            });
            (rid, true)
        };

        if self.active_resource_id != res_id {
            let full = GpuRect {
                x: 0,
                y: 0,
                width: self.cur_w,
                height: self.cur_h,
            };
            let scanout = CmdSetScanout {
                hdr: CtrlHdr::new(VIRTIO_GPU_CMD_SET_SCANOUT),
                r: full,
                scanout_id: 0,
                resource_id: res_id,
            };
            if self.submit_nodata(&scanout).is_err() {
                self.quarantine();
                return Err(DisplayError::DeviceLost);
            }
            self.active_resource_id = res_id;
        }

        let default_full = [(0u32, 0u32, self.cur_w, self.cur_h)];
        let slice = if rects.is_empty() { &default_full[..] } else { rects };
        for &(rx, ry, rw, rh) in slice {
            let cx = rx.min(self.cur_w);
            let cy = ry.min(self.cur_h);
            let cw = rw.min(self.cur_w.saturating_sub(cx));
            let ch = rh.min(self.cur_h.saturating_sub(cy));
            if cw == 0 || ch == 0 {
                continue;
            }
            let r = GpuRect {
                x: cx,
                y: cy,
                width: cw,
                height: ch,
            };
            let offset = ((cy as u64) * (self.cur_w as u64) + (cx as u64)) * 4;
            let transfer = CmdTransferToHost2d {
                hdr: CtrlHdr::new(VIRTIO_GPU_CMD_TRANSFER_TO_HOST_2D),
                r,
                offset,
                resource_id: res_id,
                padding: 0,
            };
            if self.submit_nodata(&transfer).is_err() {
                self.quarantine();
                return Err(DisplayError::DeviceLost);
            }
            let flush = CmdResourceFlush {
                hdr: CtrlHdr::new(VIRTIO_GPU_CMD_RESOURCE_FLUSH),
                r,
                resource_id: res_id,
                padding: 0,
            };
            if self.submit_nodata(&flush).is_err() {
                self.quarantine();
                return Err(DisplayError::DeviceLost);
            }
        }

        self.fence_seq = self.fence_seq.saturating_add(1);
        self.completed_fence = self.fence_seq;
        Ok((self.fence_seq, keep_pin, evicted))
    }

    pub fn fence_completed(&self, seq: u64) -> bool {
        !self.failed && self.completed_fence >= seq
    }

    fn submit_attach_backing_pages(
        &mut self,
        resource_id: u32,
        pages: &[usize],
        mut remaining: usize,
    ) -> Result<(), DisplayError> {
        let mut entries: usize = 0;
        let max_entries = (BACKING_DMA_PAGES * 4096) / core::mem::size_of::<MemEntry>();
        let dst = self.backing_dma.virt as *mut MemEntry;
        let mut run_addr: Option<u64> = None;
        let mut run_len: u32 = 0;

        for &phys in pages {
            if remaining == 0 {
                break;
            }
            let chunk = remaining.min(4096) as u32;
            remaining -= chunk as usize;
            let addr = phys as u64;
            match run_addr {
                Some(base) if base + run_len as u64 == addr && run_len.checked_add(chunk).is_some() => {
                    run_len += chunk;
                }
                Some(base) => {
                    if entries >= max_entries {
                        return Err(DisplayError::InvalidMode);
                    }
                    unsafe {
                        core::ptr::write_volatile(
                            dst.add(entries),
                            MemEntry {
                                addr: base,
                                length: run_len,
                                padding: 0,
                            },
                        );
                    }
                    entries += 1;
                    run_addr = Some(addr);
                    run_len = chunk;
                }
                None => {
                    run_addr = Some(addr);
                    run_len = chunk;
                }
            }
        }
        if let Some(base) = run_addr {
            if entries >= max_entries {
                return Err(DisplayError::InvalidMode);
            }
            unsafe {
                core::ptr::write_volatile(
                    dst.add(entries),
                    MemEntry {
                        addr: base,
                        length: run_len,
                        padding: 0,
                    },
                );
            }
            entries += 1;
        }
        if entries == 0 {
            return Err(DisplayError::InvalidMode);
        }

        let req = CmdAttachHdr {
            hdr: CtrlHdr::new(VIRTIO_GPU_CMD_RESOURCE_ATTACH_BACKING),
            resource_id,
            nr_entries: entries as u32,
        };
        let req_size = core::mem::size_of::<CmdAttachHdr>();
        let entries_bytes = entries * core::mem::size_of::<MemEntry>();
        let resp_offset = 64usize;
        let resp_size = core::mem::size_of::<CtrlHdr>();

        unsafe {
            core::ptr::write_volatile(self.cmd_dma.virt as *mut CmdAttachHdr, req);
            core::ptr::write_bytes((self.cmd_dma.virt + resp_offset) as *mut u8, 0, resp_size);

            let q = &mut self.queues[0];
            write_desc(q.desc_virt(), 0, self.cmd_dma.phys as u64, req_size as u32, VRING_DESC_F_NEXT, 1);
            write_desc(q.desc_virt(), 1, self.backing_dma.phys as u64, entries_bytes as u32, VRING_DESC_F_NEXT, 2);
            write_desc(
                q.desc_virt(),
                2,
                (self.cmd_dma.phys + resp_offset) as u64,
                resp_size as u32,
                VRING_DESC_F_WRITE,
                0,
            );

            let avail = q.avail_virt();
            let ring_slot = (q.avail_idx as usize) % q.size;
            core::ptr::write_volatile((avail + 4 + ring_slot * 2) as *mut u16, 0);
            q.avail_idx = q.avail_idx.wrapping_add(1);
            fence(Ordering::Release);
            core::ptr::write_volatile((avail + 2) as *mut u16, q.avail_idx);
            fence(Ordering::SeqCst);
            self.notify.write_u16(q.notify_offset, q.index);

            let used = q.used_virt();
            let mut spins = 0usize;
            while core::ptr::read_volatile((used + 2) as *const u16) == q.used_idx
                && spins < TIMEOUT_SPINS
            {
                core::hint::spin_loop();
                spins += 1;
            }
            if core::ptr::read_volatile((used + 2) as *const u16) == q.used_idx {
                return Err(DisplayError::DeviceLost);
            }
            fence(Ordering::Acquire);
            q.used_idx = q.used_idx.wrapping_add(1);
            let resp = core::ptr::read_volatile((self.cmd_dma.virt + resp_offset) as *const CtrlHdr);
            if resp.cmd_type == VIRTIO_GPU_RESP_OK_NODATA {
                Ok(())
            } else {
                Err(DisplayError::Io)
            }
        }
    }

    fn submit_cursor_cmd(&mut self, req: &CmdUpdateCursor) -> Result<(), DisplayError> {
        if self.failed {
            return Err(DisplayError::DeviceLost);
        }
        let req_size = core::mem::size_of::<CmdUpdateCursor>();
        let offset = 256usize;
        let virt = self.cmd_dma.virt + offset;
        let phys = (self.cmd_dma.phys + offset) as u64;
        unsafe {
            core::ptr::write_volatile(virt as *mut CmdUpdateCursor, *req);
            let q = &mut self.queues[1];
            write_desc(q.desc_virt(), 0, phys, req_size as u32, 0, 0);
            let avail = q.avail_virt();
            let ring_slot = (q.avail_idx as usize) % q.size;
            core::ptr::write_volatile((avail + 4 + ring_slot * 2) as *mut u16, 0);
            q.avail_idx = q.avail_idx.wrapping_add(1);
            fence(Ordering::Release);
            core::ptr::write_volatile((avail + 2) as *mut u16, q.avail_idx);
            fence(Ordering::SeqCst);
            self.notify.write_u16(q.notify_offset, q.index);

            let used = q.used_virt();
            let mut spins = 0usize;
            while core::ptr::read_volatile((used + 2) as *const u16) == q.used_idx
                && spins < TIMEOUT_SPINS
            {
                core::hint::spin_loop();
                spins += 1;
            }
            if core::ptr::read_volatile((used + 2) as *const u16) == q.used_idx {
                return Err(DisplayError::DeviceLost);
            }
            fence(Ordering::Acquire);
            q.used_idx = q.used_idx.wrapping_add(1);
            Ok(())
        }
    }

    fn copy_boot_pixels(&self, boot: Framebuffer) {
        let copy_w = boot.width.min(self.cur_w) as usize;
        let copy_h = boot.height.min(self.cur_h) as usize;
        if copy_w == 0 || copy_h == 0 || boot.address == 0 {
            return;
        }
        let dst_pitch = (self.cur_w as usize) * 4;
        let src_pitch = boot.pitch as usize;
        for row in 0..copy_h {
            let src = (boot.address + row * src_pitch) as *const u8;
            let dst = (self.fb_dma.virt + row * dst_pitch) as *mut u8;
            unsafe {
                core::ptr::copy_nonoverlapping(src, dst, copy_w * 4);
            }
        }
    }

    fn get_display_info(&mut self) -> Option<DisplayOne> {
        let req = CtrlHdr::new(VIRTIO_GPU_CMD_GET_DISPLAY_INFO);
        let resp: RespDisplayInfo = self.submit_cmd(&req).ok()?;
        if resp.hdr.cmd_type != VIRTIO_GPU_RESP_OK_DISPLAY_INFO {
            return None;
        }
        Some(resp.pmodes[0])
    }

    fn activate_scanout(&mut self, resource_id: u32, width: u32, height: u32) -> Result<(), DisplayError> {
        let create = CmdResourceCreate2d {
            hdr: CtrlHdr::new(VIRTIO_GPU_CMD_RESOURCE_CREATE_2D),
            resource_id,
            format: VIRTIO_GPU_FORMAT_B8G8R8X8_UNORM,
            width,
            height,
        };
        self.submit_nodata(&create)?;

        let byte_len = width
            .checked_mul(height)
            .and_then(|px| px.checked_mul(4))
            .ok_or(DisplayError::InvalidMode)?;
        let attach = CmdResourceAttachBacking {
            hdr: CtrlHdr::new(VIRTIO_GPU_CMD_RESOURCE_ATTACH_BACKING),
            resource_id,
            nr_entries: 1,
            addr: self.fb_dma.phys as u64,
            length: byte_len,
            padding: 0,
        };
        self.submit_nodata(&attach)?;

        let full = GpuRect {
            x: 0,
            y: 0,
            width,
            height,
        };
        let scanout = CmdSetScanout {
            hdr: CtrlHdr::new(VIRTIO_GPU_CMD_SET_SCANOUT),
            r: full,
            scanout_id: 0,
            resource_id,
        };
        self.submit_nodata(&scanout)?;

        let transfer = CmdTransferToHost2d {
            hdr: CtrlHdr::new(VIRTIO_GPU_CMD_TRANSFER_TO_HOST_2D),
            r: full,
            offset: 0,
            resource_id,
            padding: 0,
        };
        self.submit_nodata(&transfer)?;

        let flush = CmdResourceFlush {
            hdr: CtrlHdr::new(VIRTIO_GPU_CMD_RESOURCE_FLUSH),
            r: full,
            resource_id,
            padding: 0,
        };
        self.submit_nodata(&flush)?;
        Ok(())
    }

    fn submit_nodata<T: Copy>(&mut self, req: &T) -> Result<(), DisplayError> {
        let resp: CtrlHdr = self.submit_cmd(req)?;
        if resp.cmd_type == VIRTIO_GPU_RESP_OK_NODATA {
            Ok(())
        } else {
            Err(DisplayError::Io)
        }
    }

    fn submit_cmd<Req: Copy, Resp: Copy>(&mut self, req: &Req) -> Result<Resp, DisplayError> {
        if self.failed {
            return Err(DisplayError::DeviceLost);
        }
        let req_size = core::mem::size_of::<Req>();
        let resp_size = core::mem::size_of::<Resp>();
        let resp_offset = (req_size + 15) & !15;
        if resp_offset + resp_size > 4096 {
            return Err(DisplayError::InvalidMode);
        }

        let req_virt = self.cmd_dma.virt;
        let resp_virt = self.cmd_dma.virt + resp_offset;
        let req_phys = self.cmd_dma.phys as u64;
        let resp_phys = (self.cmd_dma.phys + resp_offset) as u64;

        unsafe {
            core::ptr::write_volatile(req_virt as *mut Req, *req);
            core::ptr::write_bytes(resp_virt as *mut u8, 0, resp_size);

            let q = &mut self.queues[0];
            write_desc(q.desc_virt(), 0, req_phys, req_size as u32, VRING_DESC_F_NEXT, 1);
            write_desc(q.desc_virt(), 1, resp_phys, resp_size as u32, VRING_DESC_F_WRITE, 0);

            let avail = q.avail_virt();
            let ring_slot = (q.avail_idx as usize) % q.size;
            core::ptr::write_volatile((avail + 4 + ring_slot * 2) as *mut u16, 0);
            q.avail_idx = q.avail_idx.wrapping_add(1);
            fence(Ordering::Release);
            core::ptr::write_volatile((avail + 2) as *mut u16, q.avail_idx);

            fence(Ordering::SeqCst);
            self.notify.write_u16(q.notify_offset, q.index);

            let used = q.used_virt();
            let mut spins = 0usize;
            while core::ptr::read_volatile((used + 2) as *const u16) == q.used_idx
                && spins < TIMEOUT_SPINS
            {
                core::hint::spin_loop();
                spins += 1;
            }
            if core::ptr::read_volatile((used + 2) as *const u16) == q.used_idx {
                return Err(DisplayError::DeviceLost);
            }
            fence(Ordering::Acquire);
            let elem_addr = used + 4 + ((q.used_idx as usize) % q.size) * 8;
            let used_id = core::ptr::read_volatile(elem_addr as *const u32);
            if core::ptr::read_volatile((used + 2) as *const u16) != q.used_idx.wrapping_add(1)
                || used_id != 0
            {
                return Err(DisplayError::DeviceLost);
            }
            q.used_idx = q.used_idx.wrapping_add(1);

            Ok(core::ptr::read_volatile(resp_virt as *const Resp))
        }
    }

    fn quarantine(&mut self) {
        if !self.failed {
            self.failed = true;
            let _ = reset_device(&self.common);
            crate::serial_write("[VIRTIO-GPU] device offline; DMA quarantined\r\n");
        }
    }
}

fn setup_queue(
    common: &MmioSlice,
    notify: &MmioSlice,
    notify_off_multiplier: u32,
    index: u16,
) -> Option<Virtq> {
    common.write_u16(COMMON_QUEUE_SELECT, index);
    let dev_size = common.read_u16(COMMON_QUEUE_SIZE) as usize;
    if dev_size < 4 || !dev_size.is_power_of_two() {
        fail_device(common);
        return None;
    }
    let size = dev_size.min(MAX_QUEUE_SIZE);
    common.write_u16(COMMON_QUEUE_SIZE, size as u16);

    let dma = match DmaRegion::allocate(QUEUE_PAGES) {
        Some(d) => d,
        None => {
            fail_device(common);
            return None;
        }
    };
    let mut vq = Virtq {
        index,
        size,
        dma,
        notify_offset: 0,
        avail_idx: 0,
        used_idx: 0,
    };
    common.write_u64_split(COMMON_QUEUE_DESC_LO, COMMON_QUEUE_DESC_HI, vq.desc_phys());
    common.write_u64_split(COMMON_QUEUE_DRIVER_LO, COMMON_QUEUE_DRIVER_HI, vq.avail_phys());
    common.write_u64_split(COMMON_QUEUE_DEVICE_LO, COMMON_QUEUE_DEVICE_HI, vq.used_phys());
    common.write_u16(COMMON_QUEUE_MSIX_VECTOR, 0xFFFF);

    let notify_off = common.read_u16(COMMON_QUEUE_NOTIFY_OFF) as usize;
    let byte_off = notify_off.checked_mul(notify_off_multiplier as usize)?;
    if byte_off + 2 > notify.length {
        fail_device(common);
        return None;
    }
    vq.notify_offset = byte_off;
    common.write_u16(COMMON_QUEUE_ENABLE, 1);
    Some(vq)
}

fn parse_virtio_caps(dev: PciDevice) -> Option<VirtioCaps> {
    let status = (pci::read_config(dev.bus, dev.device, dev.function, 0x04) >> 16) as u16;
    if (status & (1 << 4)) == 0 {
        return None;
    }
    let mut ptr = (pci::read_config(dev.bus, dev.device, dev.function, 0x34) & 0xFC) as u8;
    let mut common: Option<PciCapRegion> = None;
    let mut notify: Option<PciCapRegion> = None;
    let mut isr: Option<PciCapRegion> = None;

    let mut visited = 0u8;
    while ptr >= 0x40 && visited < 48 {
        let dw0 = pci::read_config(dev.bus, dev.device, dev.function, ptr);
        let cap_id = (dw0 & 0xFF) as u8;
        let next = ((dw0 >> 8) & 0xFC) as u8;
        let cap_len = ((dw0 >> 16) & 0xFF) as u8;
        let cfg_type = ((dw0 >> 24) & 0xFF) as u8;

        if cap_id == PCI_CAP_ID_VNDR && cap_len >= 16 {
            let dw1 = pci::read_config(dev.bus, dev.device, dev.function, ptr + 4);
            let bar = (dw1 & 0xFF) as u8;
            let offset = pci::read_config(dev.bus, dev.device, dev.function, ptr + 8);
            let length = pci::read_config(dev.bus, dev.device, dev.function, ptr + 12);
            if bar < 6 && length > 0 {
                let mult = if cfg_type == VIRTIO_PCI_CAP_NOTIFY_CFG && cap_len >= 20 {
                    pci::read_config(dev.bus, dev.device, dev.function, ptr + 16)
                } else {
                    0
                };
                let region = PciCapRegion {
                    bar,
                    offset,
                    length,
                    notify_off_multiplier: mult,
                };
                match cfg_type {
                    VIRTIO_PCI_CAP_COMMON_CFG if common.is_none() => common = Some(region),
                    VIRTIO_PCI_CAP_NOTIFY_CFG if notify.is_none() => notify = Some(region),
                    VIRTIO_PCI_CAP_ISR_CFG if isr.is_none() => isr = Some(region),
                    _ => {}
                }
            }
        }
        visited += 1;
        if next == 0 || next == ptr {
            break;
        }
        ptr = next;
    }

    Some(VirtioCaps {
        common: common?,
        notify: notify?,
        isr,
    })
}

fn map_cap_slice(dev: PciDevice, cap: &PciCapRegion) -> Option<MmioSlice> {
    let info = pci::read_bar_info(dev, cap.bar);
    let bar_phys = match info.bar {
        PciBar::Memory32(p) => p as u64,
        PciBar::Memory64(p) => p,
        _ => return None,
    };
    let end = (cap.offset as u64).checked_add(cap.length as u64)?;
    if end > info.size {
        return None;
    }
    let phys = bar_phys.checked_add(cap.offset as u64)?;
    MmioSlice::map(usize::try_from(phys).ok()?, cap.length as usize)
}

fn reset_device(common: &MmioSlice) -> bool {
    common.write_u8(COMMON_DEVICE_STATUS, 0);
    for _ in 0..TIMEOUT_SPINS {
        if common.read_u8(COMMON_DEVICE_STATUS) == 0 {
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

fn fail_device(common: &MmioSlice) {
    let s = common.read_u8(COMMON_DEVICE_STATUS);
    common.write_u8(COMMON_DEVICE_STATUS, s | STATUS_FAILED);
}

unsafe fn write_desc(base: usize, index: usize, addr: u64, len: u32, flags: u16, next: u16) {
    let ptr = base + index * VRING_DESC_SIZE;
    core::ptr::write_volatile(ptr as *mut u64, addr);
    core::ptr::write_volatile((ptr + 8) as *mut u32, len);
    core::ptr::write_volatile((ptr + 12) as *mut u16, flags);
    core::ptr::write_volatile((ptr + 14) as *mut u16, next);
}
