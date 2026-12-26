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
}
impl Owner {
    pub(super) fn new(
        pool: &PhysicalMemoryManager,
        hhdm: usize,
        kernel: &mut Mmu<'_>,
        count: usize,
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
        Some(Self { phys, count })
    }
    pub(super) fn spec(&self, index: usize) -> Option<secondary_mmu::SharedSpec> {
        (index < self.count).then_some(secondary_mmu::SharedSpec {
            phys: self.phys.as_usize(),
            index,
            count: self.count,
        })
    }
    fn page(&self) -> &SharedPage {
        unsafe { &*(BSP_SHARED_VA as *const SharedPage) }
    }
    pub(super) fn verify(&self, evidence: &Evidence) -> bool {
        let p = self.page();
        let full = (1u64 << self.count) - 1;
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
    let owner = Owner::new(pool, hhdm, kernel, 2)?;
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
        let shared = Owner::new(&child, hhdm, kernel, 2)?;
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
