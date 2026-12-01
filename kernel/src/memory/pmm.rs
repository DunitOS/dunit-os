use core::cell::UnsafeCell;

use super::serial_write;
use crate::fs::page_cache::{self, ReclaimMode};

const PAGE_SIZE: usize = 4096;
const MEMMAP_USABLE: u32 = 0;
const MAX_REGIONS: usize = 32;
const BITMAP_BYTES: usize = 65536;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct MemRegion {
    pub base: u64,
    pub length: u64,
    pub region_type: u32,
    pub _pad: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhysicalAddress(pub usize);

impl PhysicalAddress {
    pub fn as_usize(&self) -> usize {
        self.0
    }

    pub fn from_usize(addr: usize) -> Self {
        Self(addr)
    }
}

// Runtime lock order: heap / AddressSpace / device owner -> frame pool.
// The frame-pool lock is a leaf: never allocate heap, map pages, log, call a
// process callback or wait for another CPU while holding it. PIC handlers
// use preallocated storage, and the TLB NMI only touches its mailbox and CR3.
struct FramePool {
    bitmap: &'static mut [u8],
    usable_frames: usize,
    free_frames: usize,
    next_hint: usize,
}
impl FramePool {
    fn first_free_run(&self, count: usize, limit: usize) -> Option<usize> {
        let mut run = 0;
        for (index, &used) in self.bitmap[..limit.div_ceil(8)].iter().enumerate() {
            let start = index * 8;
            let width = (limit - start).min(8);
            match used {
                0xff => run = 0,
                0 => {
                    if run + width >= count {
                        return Some(start - run);
                    }
                    run += width;
                }
                _ => {
                    for bit in 0..width {
                        if used & (1 << bit) == 0 {
                            run += 1;
                            if run == count {
                                return Some(start + bit + 1 - count);
                            }
                        } else {
                            run = 0;
                        }
                    }
                }
            }
        }
        None
    }

    fn mark_free(&mut self, index: usize) -> bool {
        let mask = 1u8 << (index % 8);
        let byte = &mut self.bitmap[index / 8];
        if *byte & mask == 0 {
            return false;
        }
        *byte &= !mask;
        true
    }

    fn mark_run_free(&mut self, start: usize, end: usize) -> usize {
        let first_byte = start / 8;
        let last_byte = (end - 1) / 8;
        let mut released = 0;
        for (index, byte) in (first_byte..=last_byte).zip(&mut self.bitmap[first_byte..=last_byte]) {
            let base = index * 8;
            let low = start.saturating_sub(base);
            let high = (end - base).min(8);
            let mask = (u8::MAX << low) & (u8::MAX >> (8 - high));
            released += (*byte & mask).count_ones() as usize;
            *byte &= !mask;
        }
        released
    }

    // The first-fit search already verified that every bit in this run is
    // clear under the same lock. Interior bytes can be reserved as a slice.
    fn mark_free_run_used(&mut self, start: usize, end: usize) {
        let first = start / 8;
        let last = (end - 1) / 8;
        let low_mask = u8::MAX << (start % 8);
        let high_mask = u8::MAX >> (7 - (end - 1) % 8);
        if first == last {
            self.bitmap[first] |= low_mask & high_mask;
        } else {
            self.bitmap[first] |= low_mask;
            self.bitmap[first + 1..last].fill(u8::MAX);
            self.bitmap[last] |= high_mask;
        }
    }

    fn mark_used(&mut self, index: usize) -> bool {
        let mask = 1u8 << (index % 8);
        let byte = &mut self.bitmap[index / 8];
        if *byte & mask != 0 {
            return false;
        }
        *byte |= mask;
        true
    }
}

pub struct PhysicalMemoryManager {
    pool: crate::sync::SpinLock<FramePool>,
    total_frames: usize,
    base_addr: usize,
}

impl PhysicalMemoryManager {
    pub fn new(memory_start: usize, memory_size: usize, bitmap: &'static mut [u8]) -> Self {
        let total_frames = memory_size / PAGE_SIZE;
        let bitmap_size = (total_frames + 7) / 8;
        assert_eq!(memory_start % PAGE_SIZE, 0, "unaligned physical pool");
        assert!(
            memory_start.checked_add(total_frames * PAGE_SIZE).is_some(),
            "physical pool overflow"
        );
        assert!(
            bitmap_size <= bitmap.len(),
            "physical pool bitmap too small"
        );
        let bitmap = &mut bitmap[..bitmap_size];
        bitmap.fill(0);
        // Tail bits never name frames and must not appear allocatable.
        if total_frames % 8 != 0 {
            bitmap[bitmap_size - 1] = !((1u16 << (total_frames % 8)) - 1) as u8;
        }
        Self {
            pool: crate::sync::SpinLock::new(FramePool {
                bitmap,
                usable_frames: total_frames,
                free_frames: total_frames,
                next_hint: 0,
            }),
            total_frames,
            base_addr: memory_start,
        }
    }

    fn reserve_all_frames(&self) {
        let mut pool = self.pool.lock();
        pool.bitmap.fill(0xff);
        pool.usable_frames = 0;
        pool.free_frames = 0;
        pool.next_hint = 0;
    }

    fn mark_range_used_in_pool(&self, phys_start: usize, frame_count: usize) {
        let Some(offset) = phys_start.checked_sub(self.base_addr) else {
            return;
        };
        let first = offset / PAGE_SIZE;
        let last = first.saturating_add(frame_count).min(self.total_frames);
        let mut pool = self.pool.lock();
        let mut newly_used = 0usize;
        for index in first..last {
            if pool.mark_used(index) {
                newly_used += 1;
            }
        }
        pool.usable_frames = pool.usable_frames.saturating_sub(newly_used);
        pool.free_frames = pool.free_frames.saturating_sub(newly_used);
    }

    /// Makes only complete pages inside a usable memory-map region allocatable.
    fn mark_region_free_in_pool(&self, base: u64, length: u64) -> usize {
        let region_start = base as usize;
        let region_end = region_start.saturating_add(length as usize);
        let aligned_start = region_start.saturating_add(PAGE_SIZE - 1) & !(PAGE_SIZE - 1);
        let aligned_end = region_end & !(PAGE_SIZE - 1);
        let pool_end = self.base_addr + self.total_frames * PAGE_SIZE;
        let start = aligned_start.max(self.base_addr);
        let end = aligned_end.min(pool_end);
        if start >= end {
            return 0;
        }
        let first = (start - self.base_addr) / PAGE_SIZE;
        let last = (end - self.base_addr) / PAGE_SIZE;
        let mut pool = self.pool.lock();
        let mut newly_free = 0;
        for index in first..last {
            if pool.mark_free(index) {
                newly_free += 1;
            }
        }
        pool.usable_frames += newly_free;
        pool.free_frames += newly_free;
        newly_free
    }

    pub fn alloc_frame(&self) -> Option<PhysicalAddress> {
        let mut pool = self.pool.lock();
        if pool.free_frames == 0 || pool.bitmap.is_empty() {
            return None;
        }
        let len = pool.bitmap.len();
        let start = pool.next_hint.min(len - 1);
        let byte_index = pool.bitmap[start..]
            .iter()
            .position(|b| *b != 0xff)
            .map(|off| start + off)
            .or_else(|| pool.bitmap[..start].iter().position(|b| *b != 0xff))?;
        let bit = (!pool.bitmap[byte_index]).trailing_zeros() as usize;
        let index = byte_index * 8 + bit;
        debug_assert!(index < self.total_frames);
        pool.bitmap[byte_index] |= 1 << bit;
        pool.free_frames -= 1;
        pool.next_hint = byte_index;
        Some(PhysicalAddress(self.base_addr + index * PAGE_SIZE))
    }

    /// Allocates one frame strictly below `max_phys_end` (exclusive).
    pub fn alloc_frame_below(&self, max_phys_end: usize) -> Option<PhysicalAddress> {
        if max_phys_end <= self.base_addr {
            return None;
        }
        let limit_frames = ((max_phys_end - self.base_addr) / PAGE_SIZE).min(self.total_frames);
        if limit_frames == 0 {
            return None;
        }
        let limit_bytes = limit_frames.div_ceil(8);
        let mut pool = self.pool.lock();
        if pool.free_frames == 0 {
            return None;
        }
        for (byte_index, byte) in pool.bitmap[..limit_bytes].iter().enumerate() {
            if *byte != 0xff {
                let bit = (!*byte).trailing_zeros() as usize;
                let index = byte_index * 8 + bit;
                if index < limit_frames {
                    pool.bitmap[byte_index] |= 1 << bit;
                    pool.free_frames -= 1;
                    return Some(PhysicalAddress(self.base_addr + index * PAGE_SIZE));
                }
            }
        }
        None
    }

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

    /// First-fit contiguous run; scan and reservation form one transaction.
    pub fn alloc_contiguous(&self, count: usize) -> Option<PhysicalAddress> {
        self.alloc_contiguous_below(count, usize::MAX)
    }

    /// First-fit contiguous run whose physical end stays `<= max_phys_end`.
    pub fn alloc_contiguous_below(&self, count: usize, max_phys_end: usize) -> Option<PhysicalAddress> {
        if count == 0 || count > self.total_frames {
            return None;
        }
        if count == 1 && max_phys_end == usize::MAX {
            return self.alloc_frame();
        } // no lock held on this path
        if max_phys_end <= self.base_addr {
            return None;
        }
        let limit_frames = ((max_phys_end - self.base_addr) / PAGE_SIZE).min(self.total_frames);
        let mut pool = self.pool.lock();
        if count > pool.free_frames || count > limit_frames {
            return None;
        }
        let start = pool.first_free_run(count, limit_frames)?;
        pool.mark_free_run_used(start, start + count);
        pool.free_frames -= count;
        Some(PhysicalAddress(self.base_addr + start * PAGE_SIZE))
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

    /// Caller owns this allocated frame and has already retired all users/TLBs.
    pub fn free_frame(&self, addr: PhysicalAddress) {
        let Some(offset) = addr.0.checked_sub(self.base_addr) else {
            return;
        };
        if offset % PAGE_SIZE != 0 {
            return;
        }
        let index = offset / PAGE_SIZE;
        if index >= self.total_frames {
            return;
        }
        let mut pool = self.pool.lock();
        if pool.mark_free(index) {
            pool.free_frames += 1;
            pool.next_hint = pool.next_hint.min(index / 8);
        }
    }

    /// Releases a contiguous run after its owner has retired all users/TLBs.
    pub(crate) fn free_contiguous(&self, addr: PhysicalAddress, count: usize) {
        let Some(offset) = addr.0.checked_sub(self.base_addr) else {
            return;
        };
        if count == 0 || offset % PAGE_SIZE != 0 {
            return;
        }
        let start = offset / PAGE_SIZE;
        let Some(end) = start.checked_add(count).filter(|&end| end <= self.total_frames) else {
            return;
        };
        let mut pool = self.pool.lock();
        let released = pool.mark_run_free(start, end);
        if released != 0 {
            pool.free_frames += released;
            pool.next_hint = pool.next_hint.min(start / 8);
        }
    }

    pub fn available_memory(&self) -> usize {
        self.pool.lock().free_frames * PAGE_SIZE
    }

    pub fn total_memory(&self) -> usize {
        self.pool.lock().usable_frames * PAGE_SIZE
    }

    pub fn stats_bytes(&self) -> (u64, u64) {
        let pool = self.pool.lock();
        (
            (pool.usable_frames * PAGE_SIZE) as u64,
            (pool.free_frames * PAGE_SIZE) as u64,
        )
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

// Символы карты памяти, экспортируемые ассемблерным/C-кодом HAL до входа в Rust.
// Это `extern "C" static mut` по необходимости: их определяет и заполняет ранний
// загрузчик, Rust здесь лишь читатель. Их нельзя завернуть в `UnsafeCell`/лок,
// поэтому единственная безопасная мера — читать их ровно один раз через
// `read_volatile` в `copy_regions_from_boot` (ниже), после чего вся дальнейшая
// работа PMM идёт с локальной копией.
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

fn usable_pool_bounds(regions: &[MemRegion]) -> Option<(usize, usize)> {
    let mut first = usize::MAX;
    let mut last = 0usize;
    for region in regions {
        if region.region_type != MEMMAP_USABLE || region.length < PAGE_SIZE as u64 {
            continue;
        }
        let start = (region.base as usize).saturating_add(PAGE_SIZE - 1) & !(PAGE_SIZE - 1);
        let end = (region.base as usize).saturating_add(region.length as usize) & !(PAGE_SIZE - 1);
        if start < end {
            first = first.min(start);
            last = last.max(end);
        }
    }
    (first < last).then_some((first, last))
}

fn select_dynamic_bitmap_region(
    regions: &[MemRegion],
    pool_start: usize,
    pool_end: usize,
    bitmap_pages: usize,
) -> Option<(usize, usize)> {
    let needed_bytes = bitmap_pages.checked_mul(PAGE_SIZE)?;
    for min_base in [0x10_0000usize, PAGE_SIZE] {
        for region in regions {
            if region.region_type != MEMMAP_USABLE || region.length < needed_bytes as u64 {
                continue;
            }
            let r_start = (region.base as usize)
                .saturating_add(PAGE_SIZE - 1)
                & !(PAGE_SIZE - 1);
            let r_end = (region.base as usize).saturating_add(region.length as usize) & !(PAGE_SIZE - 1);
            let start = r_start.max(pool_start).max(min_base);
            let end = r_end.min(pool_end);
            if end >= start && end - start >= needed_bytes {
                return Some((start, bitmap_pages));
            }
        }
    }
    None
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
    let (pool_start, pool_end) = match usable_pool_bounds(regions) {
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
        let Some((bitmap_phys, pages)) =
            select_dynamic_bitmap_region(regions, pool_start, pool_end, bitmap_pages)
        else {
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
