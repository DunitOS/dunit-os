//! Group-owned coherent page for a private actual Rust CAS contention witness.
//! No shared allocator, task state or production SMP scheduling.
use super::super::secondary_atomic::SharedPage;
use super::*;
const BSP_SHARED_VA: usize = 0x2c000;

/// Own the PMM frame and active BSP alias until every possible remote
/// borrower is authoritatively OFF and roots retired. Deliberately no
/// automatic Drop: uncertain power/cleanup must retain frame+alias.
pub(super) struct Owner {
    phys: PhysicalAddress,
    count: usize,
    #[cfg(feature = "arm-secondary-child-pmm-probe")]
    child: Option<ChildOwner>,
}
impl Owner {
    pub(super) fn new(
        pool: &PhysicalMemoryManager,
        hhdm: usize,
        kernel: &mut Mmu<'_>,
        count: usize,
        #[allow(unused_variables)] with_child: bool,
    ) -> Option<Self> {
        if !(2..=MAX_APS).contains(&count) || translate(BSP_SHARED_VA, Probe::El1Read).is_some() {
            return None;
        }
        let phys = pool.alloc_frame_below(1usize << 48)?;
        let pa = phys.as_usize();
        let prepared = (|| {
            let va = hhdm.checked_add(pa)?;
            if !translated(va, pa, PAGE_SIZE, Probe::El1Write) {
                return None;
            }
            unsafe {
                ptr::write_bytes(va as *mut u8, 0, PAGE_SIZE);
                discard_initial_handshake_alias(va)?;
                kernel.map_secondary_handshake(BSP_SHARED_VA, pa)?;
                if translate(BSP_SHARED_VA, Probe::El1Write) != Some(pa)
                    || translate(BSP_SHARED_VA, Probe::El0Read).is_some()
                {
                    kernel
                        .unmap_secondary_handshake(BSP_SHARED_VA, pa)
                        .expect("unpublished shared alias");
                    return None;
                }
                ptr::write(BSP_SHARED_VA as *mut SharedPage, SharedPage::new());
                asm!("dsb sy", options(nostack));
            }
            Some(())
        })();
        if prepared.is_none() {
            if translate(BSP_SHARED_VA, Probe::El1Read).is_none() {
                pool.free_frame(phys);
            }
            return None;
        }
        let owner = Self {
            phys,
            count,
            #[cfg(feature = "arm-secondary-child-pmm-probe")]
            child: None,
        };
        #[cfg(feature = "arm-secondary-child-pmm-probe")]
        let owner = {
            let mut owner = owner;
            if with_child {
                let Some(child) = ChildOwner::new(pool, hhdm, kernel, count) else {
                    owner.release(pool, kernel)?;
                    return None;
                };
                owner.child = Some(child);
            }
            owner
        };
        Some(owner)
    }
    pub(super) fn spec(&self, index: usize) -> Option<secondary_mmu::SharedSpec> {
        #[cfg(feature = "arm-secondary-child-pmm-probe")]
        let (child_control, child_data) = self.child.as_ref().map_or((0, 0), |c| {
            (c.arena.as_usize(), c.arena.as_usize() + PAGE_SIZE)
        });
        #[cfg(not(feature = "arm-secondary-child-pmm-probe"))]
        let (child_control, child_data) = (0, 0);
        (index < self.count).then_some(secondary_mmu::SharedSpec {
            phys: self.phys.as_usize(),
            index,
            count: self.count,
            child_control,
            child_data,
        })
    }
    fn page(&self) -> &SharedPage {
        unsafe { &*(BSP_SHARED_VA as *const SharedPage) }
    }
    pub(super) fn verify(
        &self,
        evidence: &Evidence,
        #[allow(unused_variables)] uart: &mut impl Write,
    ) -> bool {
        let p = self.page();
        let full = (1u64 << self.count) - 1;
        #[cfg(feature = "arm-secondary-child-pmm-probe")]
        if let Some(child) = &self.child {
            if !child.verify(evidence, uart) {
                return false;
            }
        }
        p.arrived.load(Ordering::Acquire) == full
            && p.counter.load(Ordering::Acquire) == self.count as u64
            && p.tickets.load(Ordering::Acquire) == full
            && p.done.load(Ordering::Acquire) == full
            && p.winner.load(Ordering::Acquire) == evidence.winner
            && p.losers.load(Ordering::Acquire) == evidence.losers
            && evidence.indices == full
            && evidence.tickets == full
            && evidence.winner.count_ones() == 1
            && evidence.losers.count_ones() == (self.count - 1) as u32
            && evidence.winner & evidence.losers == 0
            && (evidence.winner | evidence.losers) == full
    }
    fn verify_incomplete_empty(&self) -> bool {
        let p = self.page();
        p.arrived.load(Ordering::Acquire) == 0
            && p.counter.load(Ordering::Acquire) == 0
            && p.winner.load(Ordering::Acquire) == 0
            && p.losers.load(Ordering::Acquire) == 0
            && p.tickets.load(Ordering::Acquire) == 0
            && p.done.load(Ordering::Acquire) == 0
    }
    fn verify_incomplete(&self) -> bool {
        let p = self.page();
        p.arrived.load(Ordering::Acquire) == 1
            && p.counter.load(Ordering::Acquire) == 0
            && p.winner.load(Ordering::Acquire) == 0
            && p.losers.load(Ordering::Acquire) == 0
            && p.tickets.load(Ordering::Acquire) == 0
            && p.done.load(Ordering::Acquire) == 0
    }
    /// Only call after all remote roots are retired (or no submission).
    pub(super) fn release(self, pool: &PhysicalMemoryManager, kernel: &mut Mmu<'_>) -> Option<()> {
        #[cfg(feature = "arm-secondary-child-pmm-probe")]
        if let Some(child) = self.child {
            child.release(pool, kernel)?;
        }
        unsafe {
            discard_initial_handshake_alias(BSP_SHARED_VA)?;
            kernel.unmap_secondary_handshake(BSP_SHARED_VA, self.phys.as_usize())?;
        }
        if translate(BSP_SHARED_VA, Probe::El1Read).is_some() {
            return None;
        }
        pool.free_frame(self.phys);
        Some(())
    }
}
#[derive(Default)]
pub(super) struct Evidence {
    indices: u64,
    tickets: u64,
    winner: u64,
    losers: u64,
    #[cfg(feature = "arm-secondary-child-pmm-probe")]
    child_mask: u64,
    #[cfg(feature = "arm-secondary-child-pmm-probe")]
    child_values: [u64; MAX_APS],
}
impl Evidence {
    pub(super) fn observe(
        &mut self,
        s: &Context,
        index: usize,
        count: usize,
        owner: &Owner,
    ) -> bool {
        if s.atomic_shared_phys != owner.phys.as_usize() as u64
            || s.atomic_shared_va != secondary_mmu::ATOMIC_HIGH as u64
            || s.atomic_index != index as u64
            || s.atomic_count != count as u64
            || s.atomic_checks != 1
            || s.atomic_attempted != 1
            || s.atomic_done != 1
            || s.atomic_ticket >= count as u64
            || s.atomic_stale > 1
            || !(secondary_compute::COMPUTE_HIGH..secondary_compute::COMPUTE_HIGH + PAGE_SIZE)
                .contains(&(s.atomic_pc as usize))
            || !(secondary_compute::COMPUTE_HIGH..secondary_compute::COMPUTE_HIGH + PAGE_SIZE)
                .contains(&(s.atomic_entry as usize))
            || s.atomic_pc < s.atomic_entry
        {
            return false;
        }
        let idx = 1u64 << index;
        let ticket = 1u64 << s.atomic_ticket;
        if self.indices & idx != 0 || self.tickets & ticket != 0 {
            return false;
        }
        self.indices |= idx;
        self.tickets |= ticket;
        if s.atomic_stale == 1 {
            if s.atomic_ticket == 0 || s.atomic_retries == 0 {
                return false;
            }
            self.losers |= idx;
        } else {
            if s.atomic_ticket != 0 {
                return false;
            }
            self.winner |= idx;
        }
        #[cfg(feature = "arm-secondary-child-pmm-probe")]
        if let Some(child) = &owner.child {
            let Some(frame) = s
                .child_frame
                .checked_sub((child.arena.as_usize() + PAGE_SIZE) as u64)
            else {
                return false;
            };
            if frame % PAGE_SIZE as u64 != 0
                || frame / PAGE_SIZE as u64 >= count as u64
                || s.child_checks != 1
                || s.child_attempted != 1
                || s.child_done != 1
                || s.child_oom != 1
                || s.child_value
                    != super::super::secondary_child_pmm::sentinel(index as u64, s.child_frame)
                || !(secondary_compute::COMPUTE_HIGH..secondary_compute::COMPUTE_HIGH + PAGE_SIZE)
                    .contains(&(s.child_pc as usize))
                || s.child_pc < s.child_pmm_entry
            {
                return false;
            }
            let frame_idx = (frame / PAGE_SIZE as u64) as usize;
            let mask = 1u64 << frame_idx;
            if self.child_mask & mask != 0 {
                return false;
            }
            self.child_mask |= mask;
            self.child_values[frame_idx] = s.child_value;
        }
        true
    }
}

/// Actual negative group: both PEs start, but the BSP sends generation 1
/// to just AP index 0. Its Rust rendezvous publishes one arrival, then
/// times out while the sibling receives no SGI. Neither may claim a
/// ticket. Retain all shared/private ownership until strict OFF.
#[allow(clippy::too_many_arguments)]
pub(super) fn prove_incomplete(
    pool: &PhysicalMemoryManager,
    hhdm: usize,
    kernel: &mut Mmu<'_>,
    method: Conduit,
    entry: usize,
    gic: SecondaryGic,
    a: (u64, usize),
    b: (u64, usize),
    uart: &mut impl Write,
) -> Option<()> {
    let before = pool.available_memory();
    let budget = frequency().checked_mul(2)?;
    let owner = Owner::new(pool, hhdm, kernel, 2, false)?;
    let mut jobs: [Option<Job<'_>>; 2] = [None, None];
    for (index, (target, local)) in [a, b].into_iter().enumerate() {
        let Some(job) = Job::prepare(
            pool,
            hhdm,
            kernel,
            method,
            target,
            entry,
            gic,
            local,
            index,
            budget,
            MAILBOX_ROUNDS,
            true,
            owner.spec(index),
        ) else {
            release_unsubmitted(&mut jobs, pool, kernel)?;
            owner.release(pool, kernel)?;
            return None;
        };
        jobs[index] = Some(job);
    }
    if !independent(&jobs) {
        release_unsubmitted(&mut jobs, pool, kernel)?;
        owner.release(pool, kernel)?;
        return None;
    }
    let submitted = jobs
        .iter_mut()
        .flatten()
        .all(|job| job.submit(method, entry).is_some());
    let mut qualified = submitted && all_ready(&mut jobs, method, gic);
    if qualified {
        let first = jobs[0].as_mut().expect("prepared first AP");
        let h = unsafe { &*(first.handshake_va as *const Handshake) };
        if h.ready.load(Ordering::Acquire) == first.cookie
            && h.generation.load(Ordering::Acquire) == 0
            && h.ack.load(Ordering::Acquire) == 0
        {
            h.command.store(
                secondary_compute::command(first.cookie, 1),
                Ordering::Relaxed,
            );
            h.generation.store(1, Ordering::Release);
            qualified = send_ipi(
                gic,
                first.target,
                first.mask.unwrap_or(u64::MAX),
                first.sender,
            )
            .is_some();
            first.sent = qualified;
        } else {
            qualified = false;
        }
    }
    if !wait_all_off(&mut jobs, method) {
        core::mem::forget(jobs);
        // No release: shared frame and alias remain reserved.
        writeln!(
            uart,
            "[ARM-SECONDARY-FAIL] AP atomic incomplete barrier OFF not confirmed; group retained"
        )
        .ok()?;
        return None;
    }
    for (index, slot) in jobs.iter_mut().enumerate() {
        let job = slot.take()?;
        let target = job.target;
        let result = job.result;
        let phase = job.phase;
        let roots = job.root_pair;
        let Some(s) = job.retire(pool, kernel)? else {
            qualified = false;
            continue;
        };
        let common = phase == Phase::Off
            && result == 0
            && s.observed_affinity == target
            && s.ap_checks == 0x3f
            && (s.observed_low as usize, s.observed_high as usize) == roots
            && s.atomic_checks == 1
            && s.atomic_index == index as u64
            && s.atomic_count == 2
            && s.atomic_done == 0
            && s.mailbox_completed == 0
            && s.token == u64::MAX
            && s.elapsed == 0;
        let valid = common
            && if index == 0 {
                s.state == 0x10d
                    && s.atomic_attempted == 1
                    && s.probe_checks == 1
                    && s.probe_retire_state == 2
                    && async_irq_witness(&s, 1)
                    && rust_service_witness(&s, 1, 0)
            } else {
                s.state == 0x109
                    && s.atomic_attempted == 0
                    && s.probe_checks == 0
                    && s.probe_retire_state == 1
                    && s.ipi_elapsed >= budget
                    && async_irq_witness(&s, 0)
                    && rust_service_witness(&s, 0, 0)
            };
        qualified &= valid;
        if !valid {
            writeln!(uart,"[ARM-SECONDARY-FAIL] AP atomic incomplete affinity={:#x} state={:#x} index={} attempted={} done={} leaf={} checks={}",target,s.state,s.atomic_index,s.atomic_attempted,s.atomic_done,s.probe_retire_state,s.atomic_checks).ok()?;
        }
    }
    qualified &= owner.verify_incomplete();
    owner.release(pool, kernel)?;
    if !qualified || pool.available_memory() != before {
        return None;
    }
    writeln!(uart,"[Green Tea] ARM AP atomic incomplete barrier: 2 actual ON/ready, one Rust arrival and missing peer, bounded abort, zero tickets, both OFF and exact shared-page/PMM reclaim").ok()
}

/// Shared-page preparation is independently owned. A real one-frame
/// child PMM admits the shared frame/active BSP alias but no AP arena.
/// Neither CPU_ON nor shared command publication may occur.
#[allow(clippy::too_many_arguments)]
pub(super) fn prove_prepare_oom(
    pool: &PhysicalMemoryManager,
    hhdm: usize,
    kernel: &mut Mmu<'_>,
    method: Conduit,
    entry: usize,
    gic: SecondaryGic,
    target: (u64, usize),
    uart: &mut impl Write,
) -> Option<()> {
    let before = pool.available_memory();
    let arena = pool.alloc_contiguous(2)?;
    let phys = arena.as_usize();
    let tested = (|| {
        let va = hhdm.checked_add(phys)?;
        if !translated(va, phys, 2 * PAGE_SIZE, Probe::El1Write) {
            return None;
        }
        let bitmap = unsafe { core::slice::from_raw_parts_mut(va as *mut u8, 1) };
        let child = PhysicalMemoryManager::new(phys.checked_add(PAGE_SIZE)?, PAGE_SIZE, bitmap);
        let shared = Owner::new(&child, hhdm, kernel, 2, false)?;
        let blocked = Job::prepare(
            &child,
            hhdm,
            kernel,
            method,
            target.0,
            entry,
            gic,
            target.1,
            0,
            frequency(),
            MAILBOX_ROUNDS,
            true,
            shared.spec(0),
        );
        let exhausted = blocked.is_none();
        if let Some(job) = blocked {
            job.retire(&child, kernel)?;
        }
        let untouched = shared.verify_incomplete_empty();
        shared.release(&child, kernel)?;
        (exhausted && untouched && child.available_memory() == PAGE_SIZE).then_some(())
    })();
    // Never return the outer child arena under a surviving active alias.
    if translate(BSP_SHARED_VA, Probe::El1Read).is_some() {
        return None;
    }
    pool.free_contiguous(arena, 2);
    tested?;
    if pool.available_memory() != before {
        return None;
    }
    writeln!(uart,"[Green Tea] ARM AP atomic shared-page OOM: real one-frame child pool, AP preparation refused before CPU_ON, untouched shared state and exact alias/PMM reclaim").ok()
}

/// Global pool retains an entire finite real child arena, comprising one
/// coherent control/bitmap page and exactly one data frame per AP. The
/// control VA is numerically identical in BSP/AP TTBR0 because the actual
/// PMM object contains a bitmap slice pointer. No global pool API is
/// mapped into the AP runtime.
#[cfg(feature = "arm-secondary-child-pmm-probe")]
struct ChildOwner {
    arena: PhysicalAddress,
    count: usize,
    hhdm: usize,
}
#[cfg(feature = "arm-secondary-child-pmm-probe")]
impl ChildOwner {
    fn new(
        pool: &PhysicalMemoryManager,
        hhdm: usize,
        kernel: &mut Mmu<'_>,
        count: usize,
    ) -> Option<Self> {
        use super::super::secondary_child_pmm::{ChildControl, CONTROL_LOW};
        if !(2..=MAX_APS).contains(&count)
            || translate(CONTROL_LOW, Probe::El1Read).is_some()
            || core::mem::size_of::<ChildControl>() > PAGE_SIZE - 64
            || core::mem::align_of::<ChildControl>() > PAGE_SIZE
        {
            return None;
        }
        let arena = pool.alloc_contiguous_below(count + 1, 1usize << 48)?;
        let phys = arena.as_usize();
        let data = phys.checked_add(PAGE_SIZE)?;
        let result = (|| {
            let va = hhdm.checked_add(phys)?;
            if !translated(va, phys, (count + 1) * PAGE_SIZE, Probe::El1Write) {
                return None;
            }
            unsafe {
                ptr::write_bytes(va as *mut u8, 0, (count + 1) * PAGE_SIZE);
                for i in 0..=count {
                    discard_initial_handshake_alias(va + i * PAGE_SIZE)?;
                }
                kernel.map_secondary_handshake(CONTROL_LOW, phys)?;
                if translate(CONTROL_LOW, Probe::El1Write) != Some(phys)
                    || translate(CONTROL_LOW, Probe::El0Read).is_some()
                {
                    kernel
                        .unmap_secondary_handshake(CONTROL_LOW, phys)
                        .expect("unpublished child PMM alias");
                    return None;
                }
                let bitmap = core::slice::from_raw_parts_mut(
                    (CONTROL_LOW + PAGE_SIZE - 64) as *mut u8,
                    count.div_ceil(8),
                );
                ptr::write(
                    CONTROL_LOW as *mut ChildControl,
                    ChildControl::new(data, count, bitmap),
                );
                asm!("dsb sy", options(nostack));
            }
            Some(())
        })();
        if result.is_none() {
            if translate(CONTROL_LOW, Probe::El1Read).is_none() {
                pool.free_contiguous(arena, count + 1);
            }
            return None;
        }
        Some(Self { arena, count, hhdm })
    }
    fn control(&self) -> &super::super::secondary_child_pmm::ChildControl {
        unsafe {
            &*(super::super::secondary_child_pmm::CONTROL_LOW
                as *const super::super::secondary_child_pmm::ChildControl)
        }
    }
    fn available(&self) -> bool {
        // Authoritative OFF (or unpublished) is a caller precondition.
        // Never block on a potentially abandoned child lock.
        for _ in 0..4096 {
            if let Some((total, free)) = self.control().pool.try_stats_weak() {
                return total == self.count * PAGE_SIZE && free == total;
            }
            local_irq::relax();
        }
        false
    }
    fn verify(&self, evidence: &Evidence, uart: &mut impl Write) -> bool {
        let full = (1u64 << self.count) - 1;
        let c = self.control();
        let available = self.available();
        if !available
            || evidence.child_mask != full
            || c.allocated.load(Ordering::Acquire) != full
            || c.frames.load(Ordering::Acquire) != full
            || c.exhausted.load(Ordering::Acquire) != full
            || c.released.load(Ordering::Acquire) != full
            || c.aborted.load(Ordering::Acquire) != 0
        {
            let _=writeln!(uart,"[ARM-SECONDARY-FAIL] child PMM shared state allocated={:#x} frames={:#x} exhausted={:#x} released={:#x} evidence={:#x} free={:?}",
                c.allocated.load(Ordering::Acquire),c.frames.load(Ordering::Acquire),c.exhausted.load(Ordering::Acquire),c.released.load(Ordering::Acquire),evidence.child_mask,c.pool.try_stats_weak());
            return false;
        }
        for index in 0..self.count {
            let Some(pa) = self.arena.as_usize().checked_add((index + 1) * PAGE_SIZE) else {
                return false;
            };
            let Some(va) = self.hhdm.checked_add(pa) else {
                return false;
            };
            if !translated(va, pa, PAGE_SIZE, Probe::El1Read) {
                return false;
            }
            unsafe {
                if cache_transfer(va, PAGE_SIZE, false).is_none()
                    || ptr::read_volatile(va as *const u64) != evidence.child_values[index]
                {
                    return false;
                }
            }
        }
        true
    }
    fn verify_abort(&self) -> bool {
        let c = self.control();
        let mask = c.frames.load(Ordering::Acquire);
        if !self.available()
            || c.allocated.load(Ordering::Acquire) != 1
            || mask.count_ones() != 1
            || c.exhausted.load(Ordering::Acquire) != 0
            || c.released.load(Ordering::Acquire) != 0
            || c.aborted.load(Ordering::Acquire) != 1
        {
            return false;
        }
        let idx = mask.trailing_zeros() as usize;
        if idx >= self.count {
            return false;
        }
        for index in 0..self.count {
            let Some(pa) = self.arena.as_usize().checked_add((index + 1) * PAGE_SIZE) else {
                return false;
            };
            let Some(va) = self.hhdm.checked_add(pa) else {
                return false;
            };
            if !translated(va, pa, PAGE_SIZE, Probe::El1Read) {
                return false;
            }
            let expected = if index == idx {
                super::super::secondary_child_pmm::sentinel(0, pa as u64)
            } else {
                0
            };
            unsafe {
                if cache_transfer(va, PAGE_SIZE, false).is_none()
                    || ptr::read_volatile(va as *const u64) != expected
                {
                    return false;
                }
            }
        }
        true
    }
    fn release(self, pool: &PhysicalMemoryManager, kernel: &mut Mmu<'_>) -> Option<()> {
        use super::super::secondary_child_pmm::{ChildControl, CONTROL_LOW};
        // Exact full release of real child frames and lock availability
        // required. A corrupted/abandoned child pool remains reserved.
        if !self.available() {
            return None;
        }
        unsafe {
            ptr::drop_in_place(CONTROL_LOW as *mut ChildControl);
            discard_initial_handshake_alias(CONTROL_LOW)?;
            kernel.unmap_secondary_handshake(CONTROL_LOW, self.arena.as_usize())?;
        }
        if translate(CONTROL_LOW, Probe::El1Read).is_some() {
            return None;
        }
        pool.free_contiguous(self.arena, self.count + 1);
        Some(())
    }
}

/// Actual partial child transaction: both APs complete generation 1 and
/// the real atomic rendezvous. BSP broadcasts TLBI, then sends gen2 to
/// only AP0. It acquires a real child frame, records a sentinel, times
/// out waiting for the missing peer, releases its own frame with the
/// independent cleanup budget, and never ACKs gen2. AP1 times out
/// waiting for its IRQ. Strict all-OFF permits exact owner retirement.
#[cfg(feature = "arm-secondary-child-pmm-probe")]
#[allow(clippy::too_many_arguments)]
pub(super) fn prove_child_incomplete(
    pool: &PhysicalMemoryManager,
    hhdm: usize,
    kernel: &mut Mmu<'_>,
    method: Conduit,
    entry: usize,
    gic: SecondaryGic,
    a: (u64, usize),
    b: (u64, usize),
    uart: &mut impl Write,
) -> Option<()> {
    let before = pool.available_memory();
    let budget = frequency().checked_mul(4)?;
    let owner = Owner::new(pool, hhdm, kernel, 2, true)?;
    let mut jobs: [Option<Job<'_>>; 2] = [None, None];
    for (index, (target, local)) in [a, b].into_iter().enumerate() {
        let Some(job) = Job::prepare(
            pool,
            hhdm,
            kernel,
            method,
            target,
            entry,
            gic,
            local,
            index,
            budget,
            MAILBOX_ROUNDS,
            true,
            owner.spec(index),
        ) else {
            release_unsubmitted(&mut jobs, pool, kernel)?;
            owner.release(pool, kernel)?;
            return None;
        };
        jobs[index] = Some(job);
    }
    if !independent(&jobs) {
        release_unsubmitted(&mut jobs, pool, kernel)?;
        owner.release(pool, kernel)?;
        return None;
    }
    let submitted = jobs
        .iter_mut()
        .flatten()
        .all(|job| job.submit(method, entry).is_some());
    let mut qualified = submitted
        && all_ready(&mut jobs, method, gic)
        && mailbox::round(&mut jobs, method, gic, 1).is_some();
    if qualified {
        unsafe {
            asm!(
                "dsb sy",
                "tlbi vmalle1is",
                "dsb sy",
                "isb",
                options(nostack)
            );
        }
        let first = jobs[0].as_mut().expect("prepared first AP");
        let h = unsafe { &*(first.handshake_va as *const Handshake) };
        if h.generation.load(Ordering::Acquire) == 1 && h.ack.load(Ordering::Acquire) == 1 {
            h.command.store(
                secondary_compute::command(first.cookie, 2),
                Ordering::Relaxed,
            );
            h.generation.store(2, Ordering::Release);
            qualified = send_ipi(
                gic,
                first.target,
                first.mask.unwrap_or(u64::MAX),
                first.sender,
            )
            .is_some();
        } else {
            qualified = false;
        }
    }
    if !wait_all_off(&mut jobs, method) {
        core::mem::forget(jobs);
        writeln!(
            uart,
            "[ARM-SECONDARY-FAIL] AP child incomplete OFF not confirmed; group retained"
        )
        .ok()?;
        return None;
    }
    let mut tickets = 0u64;
    let mut stale = 0u64;
    for (index, slot) in jobs.iter_mut().enumerate() {
        let job = slot.take()?;
        let target = job.target;
        let result = job.result;
        let phase = job.phase;
        let roots = job.root_pair;
        let Some(s) = job.retire(pool, kernel)? else {
            qualified = false;
            continue;
        };
        let common = phase == Phase::Off
            && result == 0
            && s.observed_affinity == target
            && s.ap_checks == 0x3f
            && (s.observed_low as usize, s.observed_high as usize) == roots
            && s.atomic_checks == 1
            && s.atomic_done == 1
            && s.atomic_ticket < 2
            && s.atomic_stale <= 1
            && s.mailbox_completed == 1
            && s.child_checks == 1
            && s.child_done == 0
            && s.child_oom == 0
            && s.token == u64::MAX
            && s.elapsed == 0;
        if s.atomic_ticket < 2 {
            let b = 1u64 << s.atomic_ticket;
            qualified &= tickets & b == 0;
            tickets |= b;
            stale += s.atomic_stale;
        } else {
            qualified = false;
        }
        let valid = common
            && if index == 0 {
                s.state == 0x10e
                    && s.child_attempted == 1
                    && s.probe_checks == 3
                    && s.probe_retire_state == 3
                    && async_irq_witness(&s, 2)
                    && rust_service_witness(&s, 2, 0)
            } else {
                s.state == 0x109
                    && s.child_attempted == 0
                    && s.probe_checks == 1
                    && s.probe_retire_state == 2
                    && async_irq_witness(&s, 1)
                    && rust_service_witness(&s, 1, 0)
            };
        #[cfg(feature = "arm-secondary-el0-probe")]
        {
            // User address spaces were actually prepared, but no user
            // root may be selected on the earlier missing-peer abort.
            qualified &= s.el0_root != 0 && s.el0_phase == 0 && s.el0_reject_phase == 0
                && s.el0_selected_root == 0 && s.el0_restored_root == 0
                && s.el0_reject_selected == 0 && s.el0_reject_restored == 0
                && s.el0_stack_value == 0 && s.el0_stack_brk == 0xd420_0000;
            #[cfg(feature = "arm-secondary-el0-timer-probe")]
            {qualified &= s.el0_timer.normal.selected==0 && s.el0_timer.timeout.selected==0
                && s.el0_timer.normal.irq_count==0 && s.el0_timer.timeout.irq_count==0
                && s.el0_timer.normal.restored==0 && s.el0_timer.timeout.restored==0
                && s.el0_timer.stack_flag==0;}
            #[cfg(feature = "arm-secondary-el0-alt-probe")]
            {qualified &= s.el0_alt.a.root!=0 && s.el0_alt.b.root!=0 && s.el0_alt.a.root!=s.el0_alt.b.root
                && s.el0_alt.switches==0 && s.el0_alt.kernel_switches==0
                && s.el0_alt.a.selections==0 && s.el0_alt.b.selections==0
                && s.el0_alt.a.stack_flag==0 && s.el0_alt.b.stack_flag==0
                && s.el0_alt.a.stack_sentinel==0 && s.el0_alt.b.stack_sentinel==0
                && s.el0_alt.a.stack_cookie==0 && s.el0_alt.b.stack_cookie==0
                && s.el0_alt.a.stack_brk==0xd420_0000 && s.el0_alt.b.stack_brk==0xd420_0000;}


        }
        qualified &= valid;
        if !valid {
            writeln!(uart,"[ARM-SECONDARY-FAIL] AP child incomplete affinity={:#x} state={:#x} attempted={} done={} leaf={} checks={} Rust accepted={} irq count={}",target,s.state,s.child_attempted,s.child_done,s.probe_retire_state,s.probe_checks,s.rust_calls,s.async_irq_count).ok()?;
        }
    }
    let p = owner.page();
    qualified &= tickets == 3
        && stale == 1
        && p.arrived.load(Ordering::Acquire) == 3
        && p.counter.load(Ordering::Acquire) == 2
        && p.tickets.load(Ordering::Acquire) == 3
        && p.done.load(Ordering::Acquire) == 3
        && p.winner.load(Ordering::Acquire).count_ones() == 1
        && p.losers.load(Ordering::Acquire).count_ones() == 1;
    qualified &= owner.child.as_ref().is_some_and(|c| c.verify_abort());
    owner.release(pool, kernel)?;
    if !qualified || pool.available_memory() != before {
        return None;
    }
    #[cfg(feature="arm-secondary-el0-alt-probe")]
    writeln!(uart,"[Green Tea] ARM AP alternate roots cancellation: four actual prebuilt roots never selected, untouched physical flags and sentinels, both APs OFF and exact reclaim").ok()?;
    #[cfg(feature="arm-secondary-el0-probe")]
    writeln!(uart,"[Green Tea] ARM AP EL0 cancellation: two actual prebuilt private user roots never selected on missing-peer deadline, untouched physical stacks, both OFF and exact reclaim").ok()?;
    writeln!(uart,"[Green Tea] ARM AP child PMM incomplete: 2 actual APs after atomic gen1, one real allocated/sentinel frame, missing peer bounded timeout, actual independent cleanup release, both OFF and exact child/global reclaim").ok()
}
