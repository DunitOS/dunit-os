use core::cell::UnsafeCell;

use super::serial_write;
use crate::fs::page_cache::{self, ReclaimMode};

#[path = "boot_frames.rs"]
mod boot_frames;
pub use boot_frames::MemRegion;
#[path = "acpi_region.rs"]
mod acpi_region;
use boot_frames::{first_fit, pool_bounds, MEMMAP_USABLE, PAGE_SIZE};
const MAX_REGIONS: usize = 32;
const BITMAP_BYTES: usize = 65536;

#[path = "pmm_pool.rs"]
mod pmm_pool;
pub use pmm_pool::{PhysicalAddress, PhysicalMemoryManager};
pub(crate) use pmm_pool::{PendingMappingFrame, SharedBacking};

impl PhysicalMemoryManager {
    /// Allocates a frame, shrinking unpinned page-cache entries if PMM is empty.
    pub fn alloc_frame_reclaim(&self) -> Option<PhysicalAddress> {
        if let Some(frame) = self.alloc_frame() {
            return Some(frame);
        }
        for _ in 0..8 {
            if page_cache::shrink_frames(64, ReclaimMode::Wait) == 0 {
                break;
            }
            if let Some(frame) = self.alloc_frame() {
                return Some(frame);
            }
        }
        None
    }

    /// Allocates heap backing, shrinking unpinned page-cache entries if available.
    pub fn alloc_contiguous_reclaim(&self, count: usize) -> Option<PhysicalAddress> {
        if let Some(frame) = self.alloc_contiguous(count) {
            return Some(frame);
        }
        for _ in 0..16 {
            // Cache metadata allocation may already hold the cache lock or be
            // waiting for heap growth. Never wait for that lock under growth.
            if page_cache::shrink_frames(64, ReclaimMode::Try) == 0 {
                break;
            }
            if let Some(frame) = self.alloc_contiguous(count) {
                return Some(frame);
            }
        }
        None
    }
}

/// Static backing storage for the physical-frame bitmap. Wrapped in an
/// `UnsafeCell` newtype instead of `static mut` so there is no `&'static mut`
/// aliasing UB: `init` takes a single mutable slice out of it exactly once and
/// hands ownership to the `PhysicalMemoryManager`, which is then published
/// read-only through `PMM_INSTANCE`.
struct BitmapStorage(UnsafeCell<[u8; BITMAP_BYTES]>);
unsafe impl Sync for BitmapStorage {}
static PMM_BITMAP: BitmapStorage = BitmapStorage(UnsafeCell::new([0; BITMAP_BYTES]));

/// Write-once singleton: initialised during `init`, only read afterwards via
/// `get_pmm`. The bitmap and accounting share one IRQ-safe leaf lock; a shared
/// manager reference never exposes its mutable storage.
static PMM_INSTANCE: crate::sync::OnceCell<PhysicalMemoryManager> = crate::sync::OnceCell::new();
// Serialize publication AND taking the one mutable static bitmap slice.
static PMM_INIT: crate::sync::IrqSafeSpinLock<()> = crate::sync::IrqSafeSpinLock::new(());

// The BSP Rust handoff publishes the bounded raw memory map once before PMM
// initialization. Keep its private symbol layout for the host fixture; the
// runtime PMM owns a separate copy and never mutates the boot map.
extern "C" {
    static mut boot_mem_regions: [MemRegion; 32];
    static mut boot_mem_region_count: u64;
}

#[inline(never)]
fn copy_regions_from_boot(cache: &mut [MemRegion; MAX_REGIONS]) -> usize {
    unsafe {
        let n = (boot_mem_region_count as usize).min(MAX_REGIONS);
        if n == 0 {
            return 0;
        }

        for i in 0..n {
            let src = &boot_mem_regions[i];
            cache[i] = MemRegion {
                base: core::ptr::read_volatile(&src.base),
                length: core::ptr::read_volatile(&src.length),
                region_type: core::ptr::read_volatile(&src.region_type),
                _pad: 0,
            };
        }
        n
    }
}

/// Only used for bounded firmware table reads by the wireless report. The
/// boot map is write-once and may be truncated: positive explicit coverage
/// can admit a read; lack of coverage never means an absent ACPI table.
pub(crate) fn wifi_acpi_range_known(physical:u64,length:usize)->bool{
    let mut regions=[MemRegion{base:0,length:0,region_type:0,_pad:0};MAX_REGIONS];
    let count=copy_regions_from_boot(&mut regions);
    acpi_region::covers(&regions[..count],physical,length)
}

pub fn init() -> bool {
    let _init = PMM_INIT.lock();
    if PMM_INSTANCE.is_initialized() {
        return true;
    }
    serial_write("[PMM] init start\r\n");
    serial_write("[PMM] scanning regions\r\n");

    let mut region_cache = [MemRegion {
        base: 0,
        length: 0,
        region_type: 0,
        _pad: 0,
    }; MAX_REGIONS];
    let copied = copy_regions_from_boot(&mut region_cache);
    if copied == 0 {
        serial_write("[PMM] FAIL\r\n");
        return false;
    }
    serial_write("[PMM] regions copied\r\n");

    let regions = &region_cache[..copied];
    let (pool_start, pool_end) = match pool_bounds(regions.iter().copied()) {
        Some(bounds) => bounds,
        None => {
            serial_write("[PMM] FAIL\r\n");
            return false;
        }
    };
    let pool_size = pool_end.saturating_sub(pool_start);
    if pool_size < PAGE_SIZE {
        serial_write("[PMM] FAIL\r\n");
        return false;
    }

    let total_frames = pool_size / PAGE_SIZE;
    let bitmap_size = (total_frames + 7) / 8;

    let mut reserved_bitmap: Option<(usize, usize)> = None;
    let bitmap = if bitmap_size <= BITMAP_BYTES {
        // Static backing fits spans <= 2 GiB with zero dynamic footprint.
        unsafe {
            let base = PMM_BITMAP.0.get() as *mut u8;
            core::slice::from_raw_parts_mut(base, bitmap_size)
        }
    } else {
        if crate::memory::vmm::get_hhdm_offset() == 0 {
            serial_write("[PMM] FAIL\r\n");
            return false;
        }
        let bitmap_pages = bitmap_size.div_ceil(PAGE_SIZE);
        let Some((bitmap_phys, pages)) = first_fit(
            regions.iter().copied(),
            (pool_start, pool_end),
            bitmap_pages,
        ) else {
            serial_write("[PMM] FAIL: no region for bitmap\r\n");
            return false;
        };
        reserved_bitmap = Some((bitmap_phys, pages));
        let bitmap_virt = crate::memory::vmm::phys_to_virt(bitmap_phys) as *mut u8;
        unsafe { core::slice::from_raw_parts_mut(bitmap_virt, bitmap_size) }
    };

    serial_write("[PMM] pool ready\r\n");

    let pmm = PhysicalMemoryManager::new(pool_start, pool_size, bitmap);
    pmm.reserve_all_frames();

    serial_write("[PMM] enabling usable regions\r\n");
    for region in regions {
        if region.region_type == MEMMAP_USABLE {
            pmm.mark_region_free_in_pool(region.base, region.length);
        }
    }
    if let Some((bitmap_phys, pages)) = reserved_bitmap {
        pmm.mark_range_used_in_pool(bitmap_phys, pages);
    }

    if pmm.available_memory() == 0 {
        serial_write("[PMM] FAIL: no aligned usable frames\r\n");
        return false;
    }
    serial_write("[PMM] usable regions ready\r\n");

    assert!(PMM_INSTANCE.set(pmm).is_ok());

    serial_write("[PMM] OK\r\n");
    true
}

pub fn init_pmm(memory_start: usize, memory_size: usize, bitmap: &'static mut [u8]) {
    let _init = PMM_INIT.lock();
    if PMM_INSTANCE.is_initialized() {
        return;
    }
    assert!(PMM_INSTANCE
        .set(PhysicalMemoryManager::new(
            memory_start,
            memory_size,
            bitmap,
        ))
        .is_ok());
}

pub fn get_pmm() -> Option<&'static PhysicalMemoryManager> {
    PMM_INSTANCE.get()
}

/// Returns (total_bytes, free_bytes) for the physical frame pool, or (0, 0)
/// if the PMM has not been initialized yet.
pub fn stats_bytes() -> (u64, u64) {
    match get_pmm() {
        Some(pmm) => pmm.stats_bytes(),
        None => (0, 0),
    }
}

#[cfg(feature = "boot-smoke-tests")]
#[path = "pmm_smoke.rs"]
mod smoke;
#[cfg(feature = "boot-smoke-tests")]
pub use smoke::run_concurrent_smoke;
