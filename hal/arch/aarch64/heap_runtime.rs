//! ARM bootstrap adapter for the production Green Tea heap. Until SMP is
//! admitted, exactly the hardware boot MPIDR owns the one cache slot.
//! No replacement allocator, x86 page-table APIs, or scheduler facade.
use crate::{
    boot_frames::PAGE_SIZE,
    pmm_pool::{PhysicalAddress, PhysicalMemoryManager},
    sync::OnceCell,
};
use core::{arch::asm, sync::atomic::{AtomicBool, Ordering}};
use super::mmu::{translated, Probe};

pub(crate) const CPU_COUNT: usize = 1;
const BOOTSTRAP_BYTES: usize = 2 * 1024 * 1024;

struct Memory {
    pool: PhysicalMemoryManager,
    hhdm: usize,
    boot_affinity: u64,
}
static MEMORY: OnceCell<Memory> = OnceCell::new();
static HEAP_READY: AtomicBool = AtomicBool::new(false);
static HARD_IRQ: AtomicBool = AtomicBool::new(false);

fn affinity() -> u64 {
    let mpidr: u64;
    unsafe { asm!("mrs {}, mpidr_el1", out(reg) mpidr, options(nomem, nostack)); }
    // Ignore U/MT and reserved bits. Aff3 and Aff2:0 identify the actual PE.
    mpidr & 0x0000_00ff_00ff_ffff
}

/// The BSP publishes only after reserving the bitmap, DTB and firmware
/// allocations. The mapping lifetime remains held by the boot-time TTBR1.
pub(super) fn publish(pool: PhysicalMemoryManager, hhdm: usize) -> Option<&'static PhysicalMemoryManager> {
    if crate::arch::local_irq::enabled() || hhdm == 0 || !hhdm.is_multiple_of(PAGE_SIZE) {
        return None;
    }
    MEMORY.set(Memory { pool, hhdm, boot_affinity: affinity() }).ok()?;
    Some(&MEMORY.get()?.pool)
}

fn memory() -> &'static Memory {
    let state = MEMORY.get().expect("ARM boot PMM not published");
    assert_eq!(affinity(), state.boot_affinity, "unadmitted ARM CPU entered boot heap");
    state
}

pub(crate) fn cpu_index() -> usize {
    // The logical scheduler slot is zero only for the admitted hardware CPU.
    memory();
    0
}

pub(crate) fn assert_alloc_context() {
    assert!(HEAP_READY.load(Ordering::Acquire), "ARM kernel heap not initialized");
    assert!(!HARD_IRQ.load(Ordering::Acquire), "hard IRQ reached ARM kernel heap");
    memory();
}

pub(super) struct HardIrqScope;
impl HardIrqScope {
    pub(super) fn enter() -> Self {
        memory();
        assert!(!HARD_IRQ.swap(true, Ordering::AcqRel), "unexpected nested ARM IRQ");
        Self
    }
}
impl Drop for HardIrqScope {
    fn drop(&mut self) {
        HARD_IRQ.store(false, Ordering::Release);
    }
}

/// Acquire an unpublished contiguous region. AT probes verify *all* pages
/// against their expected physical backing before granting allocator access.
/// No page-cache reclaim is available at this stage; return a real OOM.
pub(crate) fn acquire_backing(size: usize) -> Option<(PhysicalAddress, usize)> {
    let state = memory();
    if size == 0 || !size.is_multiple_of(PAGE_SIZE) || size > isize::MAX as usize {
        return None;
    }
    assert!(!HARD_IRQ.load(Ordering::Acquire));
    let frames = size / PAGE_SIZE;
    let phys = state.pool.alloc_contiguous(frames)?;
    let virt = state.hhdm.checked_add(phys.as_usize()).filter(|v| {
        v.checked_add(size).is_some() && translated(*v, phys.as_usize(), size, Probe::El1Write)
    });
    if let Some(virt) = virt {
        Some((phys, virt))
    } else {
        state.pool.free_contiguous(phys, frames);
        None
    }
}

/// A failed/redundant growth allocation was never published into the heap.
pub(crate) fn release_backing(phys: PhysicalAddress, size: usize) {
    assert!(size != 0 && size.is_multiple_of(PAGE_SIZE));
    memory().pool.free_contiguous(phys, size / PAGE_SIZE);
}

/// Bootstrap from checked normal RAM, not an unverified aliased BSS pointer.
/// Once published, these frames belong permanently to the shared heap; freed
/// blocks are reused inside it exactly as on x86.
pub(super) fn initialize() -> Option<()> {
    if HEAP_READY.load(Ordering::Acquire) || crate::arch::local_irq::enabled() {
        return None;
    }
    let (_, virt) = acquire_backing(BOOTSTRAP_BYTES)?;
    crate::allocator::init_heap(virt, BOOTSTRAP_BYTES);
    HEAP_READY.store(true, Ordering::Release);
    Some(())
}
