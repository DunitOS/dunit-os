//! Kernel heap: BSS bootstrap region, contiguous PMM growth, and cache-line-aligned
//! per-CPU small-object slab magazines (`OP8`).
//! Hard IRQs use preallocated storage; heap locks preserve the caller's IF.

use core::alloc::{GlobalAlloc, Layout};
#[cfg(all(not(test), target_arch = "x86_64"))]
use core::cell::UnsafeCell;
use core::ptr;

#[path = "allocator_core.rs"]
mod core_alloc;

pub use core_alloc::{AllocatorTelemetry, KernelHeapStats};
use core_alloc::{
    align_up_checked, decode_header, flush_half_count, size_class_for, write_slab_header,
    CpuCache, HeapInner, SlabNode, CLASS_BLOCK_SIZES, NUM_CLASSES,
};

// Own one allocator implementation; only the physical backing and CPU-local
// admission differ. The x86 host fixture retains its existing interfaces.
#[cfg(target_arch = "x86_64")]
use crate::memory::pmm::PhysicalAddress;
#[cfg(target_arch = "aarch64")]
use crate::{bootstrap::heap_runtime as arm_heap, pmm_pool::PhysicalAddress};
use crate::sync::SpinLock;

const PAGE_SIZE: usize = 4096;
const HEAP_GROW_CHUNK: usize = 1024 * 1024;
#[cfg(target_arch = "x86_64")]
const CPU_CACHE_SLOTS: usize = crate::cpu::CPU_CAPACITY;
#[cfg(target_arch = "aarch64")]
const CPU_CACHE_SLOTS: usize = arm_heap::CPU_COUNT;
#[cfg(target_arch = "x86_64")]
use crate::cpu::index as cpu_index;
#[cfg(target_arch = "aarch64")]
use arm_heap::cpu_index;

/// Acquired PMM backing that has not been published to the heap.
struct HeapRegion {
    physical: PhysicalAddress,
    virtual_start: usize,
    size: usize,
}

impl HeapRegion {
    fn acquire(min_bytes: usize) -> Option<Self> {
        let size = align_up_checked(min_bytes.max(HEAP_GROW_CHUNK), PAGE_SIZE)?;
        #[cfg(target_arch = "aarch64")]
        let (physical, virtual_start) = arm_heap::acquire_backing(size)?;
        #[cfg(target_arch = "x86_64")]
        let (physical, virtual_start) = {
            let physical = crate::memory::pmm::get_pmm()?.alloc_contiguous_reclaim(size / PAGE_SIZE)?;
            (physical, crate::memory::vmm::phys_to_virt(physical.as_usize()))
        };
        let region = Self { physical, virtual_start, size };
        if virtual_start == 0 {
            region.release();
            return None;
        }
        Some(region)
    }

    fn release(self) {
        #[cfg(target_arch = "aarch64")]
        arm_heap::release_backing(self.physical, self.size);
        #[cfg(target_arch = "x86_64")]
        {
            let pmm = crate::memory::pmm::get_pmm().expect("unpublished heap backing owns PMM frames");
            pmm.free_contiguous(self.physical, self.size / PAGE_SIZE);
        }
    }
}

#[repr(align(64))]
struct AlignedCpuCache {
    lock: SpinLock<CpuCache>,
}

impl AlignedCpuCache {
    const fn new() -> Self {
        Self {
            lock: SpinLock::new(CpuCache::new()),
        }
    }
}

pub struct KernelAllocator {
    inner: SpinLock<HeapInner>,
    growth: SpinLock<()>,
    caches: [AlignedCpuCache; CPU_CACHE_SLOTS],
}

impl KernelAllocator {
    pub const fn new() -> Self {
        const EMPTY_CACHE: AlignedCpuCache = AlignedCpuCache::new();
        Self {
            inner: SpinLock::new(HeapInner::new()),
            growth: SpinLock::new(()),
            caches: [EMPTY_CACHE; CPU_CACHE_SLOTS],
        }
    }

    pub fn init(&self, heap_start: usize, heap_size: usize) {
        self.inner.lock().add_bootstrap(heap_start, heap_size);
    }

    pub fn stats(&self) -> KernelHeapStats {
        let inner = self.inner.lock();
        let cached = self.caches.iter().map(|cache| cache.lock.lock().free_bytes).sum();
        inner.stats(cached)
    }

    #[allow(dead_code)]
    pub fn telemetry(&self) -> AllocatorTelemetry {
        let inner = self.inner.lock();
        let mut counters = inner.telemetry;
        for cache in &self.caches {
            counters.add(cache.lock.lock().telemetry);
        }
        counters
    }

    unsafe fn take_cached(cache: &mut CpuCache, class_idx: usize) -> *mut u8 {
        let node = cache.pop(class_idx);
        if node.is_null() {
            return ptr::null_mut();
        }
        cache.telemetry.fast_allocs += 1;
        write_slab_header(node, class_idx)
    }

    // Shared-list operations always acquire the heap before a magazine.
    unsafe fn allocate_locked(
        &self,
        inner: &mut HeapInner,
        layout: Layout,
        small: Option<(usize, usize)>,
    ) -> *mut u8 {
        let result = if let Some((class_idx, slot)) = small {
            let mut cache = self.caches[slot].lock.lock();
            let cached = Self::take_cached(&mut cache, class_idx);
            if !cached.is_null() {
                return cached;
            }
            let (start, count) = inner.refill_class(class_idx);
            if count == 0 {
                return ptr::null_mut();
            }
            let bytes = CLASS_BLOCK_SIZES[class_idx];
            for index in 1..count {
                cache.push(class_idx, (start + index * bytes) as *mut SlabNode);
            }
            cache.telemetry.refills += 1;
            write_slab_header(start as *mut SlabNode, class_idx)
        } else {
            inner.alloc_from_free_list(layout)
        };
        if !result.is_null() {
            inner.telemetry.global_allocs += 1;
        }
        result
    }

    unsafe fn drain_caches(&self, inner: &mut HeapInner) {
        for slot in &self.caches {
            let mut cache = slot.lock.lock();
            if cache.free_bytes == 0 {
                continue;
            }
            for class_idx in 0..NUM_CLASSES {
                Self::flush_class(inner, &mut cache, class_idx, usize::MAX);
            }
        }
    }

    unsafe fn flush_class(inner: &mut HeapInner, cache: &mut CpuCache, class_idx: usize, limit: usize) {
        let head = cache.take_batch(class_idx, limit);
        if !head.is_null() {
            cache.telemetry.flushes += 1;
            inner.reclaim_class(class_idx, head);
        }
    }

    unsafe fn dealloc_small(&self, class_idx: usize, node: *mut SlabNode) {
        let slot = &self.caches[cpu_index()];
        {
            let mut cache = slot.lock.lock();
            if !cache.is_full(class_idx) {
                cache.push(class_idx, node);
                cache.telemetry.fast_frees += 1;
                return;
            }
        }

        let mut inner = self.inner.lock();
        let mut cache = slot.lock.lock();
        if cache.is_full(class_idx) {
            Self::flush_class(&mut inner, &mut cache, class_idx, flush_half_count(class_idx));
        }
        cache.push(class_idx, node);
    }
}

unsafe impl GlobalAlloc for KernelAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        #[cfg(all(feature = "boot-smoke-tests", target_arch = "x86_64", not(test)))]
        assert_outside_hard_irq();
        #[cfg(target_arch = "aarch64")]
        arm_heap::assert_alloc_context();

        let small = size_class_for(layout).map(|class| (class, cpu_index()));
        if let Some((class_idx, slot)) = small {
            let result = Self::take_cached(&mut self.caches[slot].lock.lock(), class_idx);
            if !result.is_null() {
                return result;
            }
        }

        let result = self.allocate_locked(&mut self.inner.lock(), layout, small);
        if !result.is_null() {
            return result;
        }

        // Coordinate only callers that exhaust the free list. They recheck
        // after any earlier growth publishes its frames, before asking the PMM.
        let _growth = self.growth.lock();
        {
            let mut inner = self.inner.lock();
            let result = self.allocate_locked(&mut inner, layout, small);
            if !result.is_null() {
                return result;
            }
            // Reuse cached blocks across size classes before growing the heap.
            self.drain_caches(&mut inner);
            let result = self.allocate_locked(&mut inner, layout, small);
            if !result.is_null() {
                return result;
            }
        }

        // A contiguous PMM search must not hold the heap lock. A free can
        // satisfy this allocation while the search runs.
        let required = layout
            .size()
            .saturating_add(layout.align())
            .saturating_add(core::mem::size_of::<core_alloc::AllocationHeader>())
            .saturating_add(core::mem::size_of::<core_alloc::FreeBlock>());
        let growth = HeapRegion::acquire(required);
        let mut inner = self.inner.lock();
        let result = self.allocate_locked(&mut inner, layout, small);
        if !result.is_null() {
            drop(inner);
            if let Some(region) = growth {
                region.release();
            }
            return result;
        }
        let Some(region) = growth else {
            return ptr::null_mut();
        };
        inner.add_free_region(region.virtual_start, region.size);
        inner.total_bytes += region.size;
        self.allocate_locked(&mut inner, layout, small)
    }

    unsafe fn dealloc(&self, ptr: *mut u8, _layout: Layout) {
        #[cfg(all(feature = "boot-smoke-tests", target_arch = "x86_64", not(test)))]
        assert_outside_hard_irq();
        #[cfg(target_arch = "aarch64")]
        arm_heap::assert_alloc_context();
        if ptr.is_null() {
            return;
        }
        let (block_start, block_size, small_class) = decode_header(ptr);
        if let Some(class_idx) = small_class {
            self.dealloc_small(class_idx, block_start as *mut SlabNode);
            return;
        }
        let mut inner = self.inner.lock();
        inner.telemetry.global_frees += 1;
        inner.dealloc_large(block_start, block_size);
    }
}

#[cfg(all(feature = "boot-smoke-tests", target_arch = "x86_64", not(test)))]
fn assert_outside_hard_irq() {
    use core::sync::atomic::Ordering::Relaxed;
    assert!(!crate::cpu::runtime().hard_irq.load(Relaxed), "hard IRQ reached the heap");
}

#[cfg(all(feature = "boot-smoke-tests", target_arch = "x86_64", not(test)))]
pub(crate) fn verify_irq_progress(wait_for: impl FnOnce() -> bool) {
    let _growth = ALLOCATOR.growth.lock();
    let _heap = ALLOCATOR.inner.lock();
    assert!(crate::sync::interrupts_enabled());
    assert!(wait_for(), "PIT stalled while heap guards were held");
}

#[cfg(not(test))]
#[global_allocator]
static ALLOCATOR: KernelAllocator = KernelAllocator::new();

#[cfg(not(test))]
pub fn init_heap(heap_start: usize, heap_size: usize) {
    ALLOCATOR.init(heap_start, heap_size);
}

#[cfg(not(test))]
#[allow(dead_code)]
pub fn heap_stats() -> KernelHeapStats {
    ALLOCATOR.stats()
}

#[cfg(not(test))]
#[allow(dead_code)]
pub fn allocator_telemetry() -> AllocatorTelemetry {
    ALLOCATOR.telemetry()
}

// Boot initializes the allocator with this buffer once, using raw pointers.
#[repr(align(4096))]
#[cfg(all(not(test), target_arch = "x86_64"))]
struct AlignedHeap(UnsafeCell<[u8; 2 * 1024 * 1024]>);
#[cfg(all(not(test), target_arch = "x86_64"))]
unsafe impl Sync for AlignedHeap {}

#[cfg(all(not(test), target_arch = "x86_64"))]
static KERNEL_HEAP: AlignedHeap = AlignedHeap(UnsafeCell::new([0; 2 * 1024 * 1024]));

#[cfg(all(not(test), target_arch = "x86_64"))]
pub fn init() {
    crate::memory::serial_write("[HEAP] START\r\n");

    let heap_start = KERNEL_HEAP.0.get() as *const u8 as usize;
    let heap_size = core::mem::size_of::<[u8; 2 * 1024 * 1024]>();
    init_heap(heap_start, heap_size);

    crate::memory::serial_write("[HEAP] OK (PMM-backed, per-CPU slab, growable)\r\n");
}

#[cfg(test)]
pub fn heap_stats() -> KernelHeapStats {
    KernelHeapStats::default()
}
