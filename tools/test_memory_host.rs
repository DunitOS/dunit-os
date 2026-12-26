//! Actual kernel heap and ELF parser with host CPU identity and physical backing.
#[allow(dead_code)]
#[path = "../kernel/src/arch/mod.rs"]
mod arch;
#[allow(dead_code)]
#[path = "../kernel/src/sync.rs"]
mod actual_sync;
mod sync {
    use crate::actual_sync::{SpinLock as RawSpinLock, SpinLockGuard};
    use std::ops::{Deref, DerefMut};

    std::thread_local! {
        pub static HEAP_HELD: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }
    pub struct SpinLock<T>(RawSpinLock<T>);
    pub struct Guard<'a, T>(SpinLockGuard<'a, T>);

    impl<T> SpinLock<T> {
        pub const fn new(value: T) -> Self {
            Self(RawSpinLock::new(value))
        }
        pub fn lock(&self) -> Guard<'_, T> {
            let guard = self.0.lock();
            // The heap's free-list lock contains state. Its separate growth
            // coordinator has a zero-sized payload.
            if std::mem::size_of::<T>() != 0 {
                HEAP_HELD.with(|depth| depth.set(depth.get() + 1));
            }
            Guard(guard)
        }
    }
    impl<T> Deref for Guard<'_, T> {
        type Target = T;
        fn deref(&self) -> &T {
            &self.0
        }
    }
    impl<T> DerefMut for Guard<'_, T> {
        fn deref_mut(&mut self) -> &mut T {
            &mut self.0
        }
    }
    impl<T> Drop for Guard<'_, T> {
        fn drop(&mut self) {
            if std::mem::size_of::<T>() != 0 {
                HEAP_HELD.with(|depth| depth.set(depth.get() - 1));
            }
        }
    }
}
mod cpu {
    use std::cell::Cell;

    pub const CPU_CAPACITY: usize = 8;
    std::thread_local! {
        pub static INDEX: Cell<usize> = const { Cell::new(0) };
    }
    pub fn index() -> usize {
        INDEX.with(Cell::get)
    }
}
#[allow(dead_code)]
#[path = "../kernel/src/allocator.rs"]
mod allocator;
#[allow(dead_code)]
#[path = "../kernel/src/elf/parser.rs"]
mod elf;

use std::alloc::{alloc_zeroed, dealloc, GlobalAlloc, Layout};
use std::cell::RefCell;
use std::collections::BTreeSet;

#[derive(Default)]
struct Backing {
    regions: Vec<(usize, Layout)>,
    live: BTreeSet<usize>,
    available: usize,
    fail_mapping: bool,
}
impl Drop for Backing {
    fn drop(&mut self) {
        for (address, layout) in self.regions.drain(..) {
            unsafe { dealloc(address as *mut u8, layout) };
        }
    }
}
thread_local! {
    static BACKING: RefCell<Backing> = RefCell::new(Backing::default());
    static ON_GROW: RefCell<Option<Box<dyn FnOnce()>>> = RefCell::new(None);
}
mod memory {
    pub mod pmm {
        #[derive(Clone, Copy)]
        pub struct PhysicalAddress(usize);
        impl PhysicalAddress {
            pub fn from_usize(address: usize) -> Self {
                Self(address)
            }
            pub fn as_usize(self) -> usize {
                self.0
            }
        }
        pub struct Pmm;
        pub fn get_pmm() -> Option<&'static Pmm> {
            Some(&Pmm)
        }
        impl Pmm {
            pub fn alloc_contiguous_reclaim(&self, pages: usize) -> Option<PhysicalAddress> {
                assert_eq!(crate::sync::HEAP_HELD.with(std::cell::Cell::get), 0);
                if let Some(hook) = crate::ON_GROW.with(|hook| hook.borrow_mut().take()) {
                    hook();
                }
                crate::BACKING.with(|pool| {
                    let mut pool = pool.borrow_mut();
                    if pages > pool.available {
                        return None;
                    }
                    let layout = std::alloc::Layout::from_size_align(pages * 4096, 4096).unwrap();
                    let address = unsafe { std::alloc::alloc_zeroed(layout) } as usize;
                    assert_ne!(address, 0);
                    pool.regions.push((address, layout));
                    for page in 0..pages {
                        assert!(pool.live.insert(address + page * 4096));
                    }
                    pool.available -= pages;
                    Some(PhysicalAddress(address))
                })
            }
            pub fn free_contiguous(&self, frame: PhysicalAddress, pages: usize) {
                assert_eq!(crate::sync::HEAP_HELD.with(std::cell::Cell::get), 0);
                crate::BACKING.with(|pool| {
                    let mut pool = pool.borrow_mut();
                    for page in 0..pages {
                        assert!(
                            pool.live.remove(&(frame.0 + page * 4096)),
                            "frame freed twice or outside allocation"
                        );
                    }
                    pool.available += pages;
                });
            }
        }
    }
    pub mod vmm {
        pub fn phys_to_virt(physical: usize) -> usize {
            crate::BACKING.with(|pool| {
                if pool.borrow().fail_mapping {
                    0
                } else {
                    physical
                }
            })
        }
    }
}

struct Heap {
    allocator: allocator::KernelAllocator,
    address: usize,
    layout: Layout,
}
impl Heap {
    fn new(bytes: usize) -> Self {
        let layout = Layout::from_size_align(bytes, 4096).unwrap();
        let address = unsafe { alloc_zeroed(layout) } as usize;
        assert_ne!(address, 0);
        let allocator = allocator::KernelAllocator::new();
        allocator.init(address, bytes);
        Self {
            allocator,
            address,
            layout,
        }
    }
    fn assert_reclaimed(&self) {
        let stats = self.allocator.stats();
        assert_eq!(stats.free_bytes, stats.total_bytes);
        assert_eq!(stats.used_bytes, 0);
        assert_eq!(stats.free_blocks, 1);
    }
}
impl Drop for Heap {
    fn drop(&mut self) {
        unsafe { dealloc(self.address as *mut u8, self.layout) };
    }
}

#[test]
fn mixed_sizes_alignments_and_reverse_free_reclaim_the_real_heap() {
    let heap = Heap::new(65536);
    for align in [1, 2, 8, 16, 64, 256, 4096] {
        let mut allocations = Vec::new();
        for size in [0, 1, 7, 8, 15, 31, 63, 127, 255, 511, 1023] {
            let layout = Layout::from_size_align(size, align).unwrap();
            let ptr = unsafe { heap.allocator.alloc(layout) };
            assert!(!ptr.is_null());
            assert_eq!(ptr as usize % align, 0);
            assert!(ptr as usize >= heap.address);
            assert!(ptr as usize + size <= heap.address + heap.layout.size());
            unsafe { ptr.write_bytes(size as u8, size) };
            allocations.push((ptr, layout, size as u8));
        }
        for (ptr, layout, byte) in allocations.into_iter().rev() {
            assert!(unsafe { std::slice::from_raw_parts(ptr, layout.size()) }
                .iter()
                .all(|&b| b == byte));
            unsafe { heap.allocator.dealloc(ptr, layout) };
        }
        heap.assert_reclaimed();
    }
}

#[test]
fn exhaustion_and_small_tail_preserve_accounting_and_reuse() {
    let heap = Heap::new(4096);
    let layout = Layout::from_size_align(4096 - 24, 8).unwrap();
    let ptr = unsafe { heap.allocator.alloc(layout) };
    assert!(!ptr.is_null());
    assert_eq!(heap.allocator.stats().free_bytes, 0);
    assert!(unsafe { heap.allocator.alloc(Layout::new::<u64>()) }.is_null());
    unsafe { heap.allocator.dealloc(ptr, layout) };
    heap.assert_reclaimed();
    let impossible = Layout::from_size_align(65536, 4096).unwrap();
    assert!(unsafe { heap.allocator.alloc(impossible) }.is_null());
    heap.assert_reclaimed();
}

#[test]
fn alignment_prefix_stays_usable_when_the_allocation_reaches_the_end() {
    let heap = Heap::new(8192);
    let aligned = Layout::from_size_align(4096, 4096).unwrap();
    let small = Layout::from_size_align(2048, 16).unwrap();
    let last = unsafe { heap.allocator.alloc(aligned) };
    assert_eq!(last as usize, heap.address + 4096);
    assert_eq!(heap.allocator.stats().free_blocks, 1);
    assert_eq!(heap.allocator.stats().free_bytes, 4080);
    let first = unsafe { heap.allocator.alloc(small) };
    assert_eq!(first as usize, heap.address + 16);
    unsafe {
        last.write_bytes(0xab, aligned.size());
        first.write_bytes(0xcd, small.size());
        assert!(std::slice::from_raw_parts(last, aligned.size()).iter().all(|&b| b == 0xab));
        heap.allocator.dealloc(last, aligned);
        heap.allocator.dealloc(first, small);
    }
    heap.assert_reclaimed();
}

#[test]
fn concurrent_allocations_do_not_overlap_or_lose_free_blocks() {
    let heap = Heap::new(1 << 20);
    std::thread::scope(|scope| {
        for tag in 1..=8u8 {
            let allocator = &heap.allocator;
            scope.spawn(move || {
                cpu::INDEX.with(|cpu| cpu.set(usize::from(tag - 1)));
                for round in 0..2000 {
                    let layout =
                        Layout::from_size_align(1 + round % 1024, 1 << (round % 9)).unwrap();
                    let ptr = unsafe { allocator.alloc(layout) };
                    assert!(!ptr.is_null());
                    unsafe { ptr.write_bytes(tag, layout.size()) };
                    std::thread::yield_now();
                    assert!(unsafe { std::slice::from_raw_parts(ptr, layout.size()) }
                        .iter()
                        .all(|&b| b == tag));
                    unsafe { allocator.dealloc(ptr, layout) };
                }
            });
        }
    });
    let whole_heap = Layout::from_size_align(heap.layout.size() - 24, 8).unwrap();
    let pointer = unsafe { heap.allocator.alloc(whole_heap) };
    assert_eq!(pointer as usize, heap.address + 16);
    unsafe { heap.allocator.dealloc(pointer, whole_heap) };
    heap.assert_reclaimed();
}

#[test]
fn pressure_reclaims_remote_cached_blocks_across_size_classes() {
    let heap = Heap::new(16 * 1024);
    std::thread::scope(|scope| {
        scope.spawn(|| unsafe {
            cpu::INDEX.with(|cpu| cpu.set(1));
            for size in [8, 32, 64, 128, 300] {
                let layout = Layout::from_size_align(size, 8).unwrap();
                let first = heap.allocator.alloc(layout);
                assert!(!first.is_null());
                heap.allocator.dealloc(first, layout);
                let second = heap.allocator.alloc(layout);
                assert_eq!(second, first);
                heap.allocator.dealloc(second, layout);
            }
        }).join().unwrap();
    });
    assert_eq!(heap.allocator.telemetry().fast_allocs, 5);
    assert_eq!(heap.allocator.stats().free_bytes, heap.layout.size() as u64);

    let layout = Layout::from_size_align(heap.layout.size() - 24, 8).unwrap();
    let pointer = unsafe { heap.allocator.alloc(layout) };
    assert_eq!(pointer as usize, heap.address + 16);
    assert_eq!(heap.allocator.stats().total_bytes, heap.layout.size() as u64);
    unsafe { heap.allocator.dealloc(pointer, layout) };
    heap.assert_reclaimed();
}

#[test]
fn growth_and_reuse_keep_the_same_physical_backing() {
    BACKING.with(|pool| pool.borrow_mut().available = 256);
    let allocator = allocator::KernelAllocator::new();
    let layout = Layout::from_size_align(8192, 4096).unwrap();
    let ptr = unsafe { allocator.alloc(layout) };
    assert!(!ptr.is_null());
    unsafe {
        ptr.write_bytes(0xa5, layout.size());
        allocator.dealloc(ptr, layout)
    };
    let stats = allocator.stats();
    assert_eq!(stats.total_bytes, 1 << 20);
    assert_eq!(stats.free_bytes, stats.total_bytes);
    let again = unsafe { allocator.alloc(layout) };
    assert_eq!(ptr, again);
    unsafe { allocator.dealloc(again, layout) };
    BACKING.with(|pool| {
        let pool = pool.borrow();
        assert_eq!(pool.regions.len(), 1);
        assert_eq!(pool.live.len(), 256);
        assert_eq!(pool.available, 0);
    });
}

#[test]
fn growth_retries_a_concurrent_free_and_returns_unpublished_backing() {
    use std::sync::Arc;

    let heap = Arc::new(Heap::new(4096));
    let layout = Layout::from_size_align(4096 - 24, 8).unwrap();
    let first = unsafe { heap.allocator.alloc(layout) };
    assert!(!first.is_null());
    assert_eq!(heap.allocator.stats().free_bytes, 0);
    let address = first as usize;
    let hook_heap = Arc::clone(&heap);
    ON_GROW.with(|hook| {
        *hook.borrow_mut() = Some(Box::new(move || unsafe {
            hook_heap.allocator.dealloc(address as *mut u8, layout);
        }));
    });
    BACKING.with(|pool| pool.borrow_mut().available = 256);
    let next = unsafe { heap.allocator.alloc(layout) };
    assert_eq!(next, first);
    assert_eq!(heap.allocator.stats().total_bytes, 4096);
    BACKING.with(|pool| {
        let pool = pool.borrow();
        assert_eq!(pool.regions.len(), 1);
        assert_eq!(pool.available, 256);
        assert!(pool.live.is_empty());
    });
    unsafe { heap.allocator.dealloc(next, layout) };
    heap.assert_reclaimed();
}

#[test]
fn failed_growth_mapping_returns_every_acquired_frame() {
    BACKING.with(|pool| {
        let mut pool = pool.borrow_mut();
        pool.available = 256;
        pool.fail_mapping = true;
    });
    let allocator = allocator::KernelAllocator::new();
    assert!(unsafe { allocator.alloc(Layout::new::<u64>()) }.is_null());
    assert_eq!(allocator.stats().total_bytes, 0);
    BACKING.with(|pool| {
        let pool = pool.borrow();
        assert_eq!(pool.available, 256);
        assert!(pool.live.is_empty());
    });
}

#[test]
#[ignore = "manual OP8 heap benchmark"]
fn heap_fixed_work() {
    use std::sync::Barrier;
    use std::time::Instant;

    const GROUPS: usize = 32_768;
    const BATCH: usize = 16;
    for workers in [1, 2, 4, 8] {
        for trial in 0..6 {
            let heap = Heap::new(1 << 20);
            let start_gate = Barrier::new(workers + 1);
            let elapsed = std::thread::scope(|scope| {
                let mut threads = Vec::with_capacity(workers);
                for worker in 0..workers {
                    let allocator = &heap.allocator;
                    let gate = &start_gate;
                    threads.push(scope.spawn(move || {
                        cpu::INDEX.with(|cpu| cpu.set(worker));
                        let layout = Layout::from_size_align(48, 8).unwrap();
                        gate.wait();
                        for group in (worker..GROUPS).step_by(workers) {
                            let mut pointers = [std::ptr::null_mut(); BATCH];
                            for (index, pointer) in pointers.iter_mut().enumerate() {
                                let value = group * BATCH + index;
                                *pointer = unsafe { allocator.alloc(layout) };
                                assert!(!pointer.is_null());
                                unsafe { pointer.cast::<usize>().write(value) };
                            }
                            for (index, pointer) in pointers.into_iter().enumerate() {
                                unsafe {
                                    assert_eq!(pointer.cast::<usize>().read(), group * BATCH + index);
                                    allocator.dealloc(pointer, layout);
                                }
                            }
                        }
                    }));
                }
                let start = Instant::now();
                start_gate.wait();
                for thread in threads {
                    thread.join().unwrap();
                }
                start.elapsed()
            });
            let stats = heap.allocator.stats();
            assert_eq!(stats.total_bytes, heap.layout.size() as u64);
            assert_eq!(stats.free_bytes, stats.total_bytes);
            println!(
                "workers={workers} trial={trial} work={} elapsed_ns={}",
                GROUPS * BATCH,
                elapsed.as_nanos()
            );
        }
    }
}

#[test]
#[ignore = "manual OP8 mixed-size and alignment benchmark"]
fn heap_fragmentation() {
    const HEAP_BYTES: usize = 1024 * 1024;
    const PROBE_STEP: usize = 4096;
    const ROUNDS: usize = 64;
    const SIZES: [usize; 8] = [24, 48, 96, 192, 400, 1200, 3072, 6000];
    const ALIGNS: [usize; 8] = [8, 16, 32, 64, 128, 256, 1024, 4096];

    for (scene, high_alignments) in [("mixed", false), ("aligned", true)] {
        for trial in 0..6 {
            let heap = Heap::new(HEAP_BYTES);
            let mut live: [Option<(*mut u8, Layout, u8)>; 192] = [None; 192];
            let start = std::time::Instant::now();
            for round in 0..ROUNDS {
                for slot in (round % 3..live.len()).step_by(3) {
                    if let Some((pointer, layout, byte)) = live[slot].take() {
                        unsafe {
                            assert_eq!(pointer.read(), byte);
                            assert_eq!(pointer.add(layout.size() - 1).read(), byte);
                            heap.allocator.dealloc(pointer, layout);
                        }
                    }
                }
                for (slot, entry) in live.iter_mut().enumerate() {
                    if entry.is_some() {
                        continue;
                    }
                    let size = SIZES[(round * 5 + slot) % SIZES.len()];
                    let align = if high_alignments {
                        ALIGNS[(round + slot * 5) % ALIGNS.len()]
                    } else {
                        8 << (slot % 2)
                    };
                    let layout = Layout::from_size_align(size, align).unwrap();
                    let pointer = unsafe { heap.allocator.alloc(layout) };
                    assert!(!pointer.is_null());
                    assert_eq!(pointer as usize % align, 0);
                    let byte = (round * 17 + slot) as u8;
                    unsafe {
                        pointer.write(byte);
                        pointer.add(size - 1).write(byte);
                    }
                    *entry = Some((pointer, layout, byte));
                }
            }
            let elapsed_ns = start.elapsed().as_nanos();
            let stats = heap.allocator.stats();
            let requested: u64 = live
                .iter()
                .flatten()
                .map(|(_, layout, _)| layout.size() as u64)
                .sum();
            // Failed probes drain magazines before returning. With no PMM backing,
            // the first success finds the largest usable request on this grid.
            let largest = (1..=HEAP_BYTES / PROBE_STEP)
                .rev()
                .map(|steps| steps * PROBE_STEP)
                .find(|&size| {
                    let layout = Layout::from_size_align(size, 16).unwrap();
                    let pointer = unsafe { heap.allocator.alloc(layout) };
                    if pointer.is_null() {
                        return false;
                    }
                    unsafe { heap.allocator.dealloc(pointer, layout) };
                    true
                })
                .unwrap();
            assert_eq!(stats.total_bytes, HEAP_BYTES as u64);
            assert!(stats.free_bytes >= largest as u64);
            assert!(stats.used_bytes >= requested);
            for (pointer, layout, byte) in live.into_iter().flatten() {
                unsafe {
                    assert_eq!(pointer.read(), byte);
                    assert_eq!(pointer.add(layout.size() - 1).read(), byte);
                    heap.allocator.dealloc(pointer, layout);
                }
            }
            let layout = Layout::from_size_align(HEAP_BYTES - 16, 16).unwrap();
            let pointer = unsafe { heap.allocator.alloc(layout) };
            assert_eq!(pointer as usize, heap.address + 16);
            unsafe { heap.allocator.dealloc(pointer, layout) };
            heap.assert_reclaimed();
            println!(
                "scene={scene} trial={trial} requested={requested} used={} free={} free_runs={} largest={largest} elapsed_ns={elapsed_ns}",
                stats.used_bytes, stats.free_bytes, stats.free_blocks,
            );
        }
    }
}
