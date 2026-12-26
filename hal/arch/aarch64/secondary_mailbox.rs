//! Strictly bounded private CPU mailbox. No arbitrary operation selector,
//! kernel pointer, heap/scheduler access, user ABI, or cross-CPU task dispatch.
//! Each AP has its own identically attributed coherent page on both PEs.
use super::*;

use super::super::secondary_compute::{command, digest, response};
fn handshake<'j>(job: &'j Job<'_>) -> &'j Handshake {
    // Job owns this live matching coherent BSP alias until strict OFF
    // proves that retire() may remove it; no HHDM reads while AP is online.
    unsafe { &*(job.handshake_va as *const Handshake) }
}
/// Preflight every target before any command publication, publish all slots
/// before sending every directed SGI, then observe the full reply barrier.
pub(super) fn round(
    jobs: &mut [Option<Job<'_>>],
    method: Conduit,
    gic: SecondaryGic,
    generation: u64,
) -> Option<()> {
    if !(1..=MAILBOX_ROUNDS).contains(&generation)
        || jobs.iter().flatten().count() == 0
        || !route_valid(jobs, gic)
    {
        return None;
    }
    for job in jobs.iter_mut().flatten() {
        if job.poll(method) != Some(0) || job.phase != Phase::Submitted {
            return None;
        }
        let h = handshake(job);
        let previous = generation - 1;
        if h.ready.load(Ordering::Acquire) != job.cookie
            || h.generation.load(Ordering::Acquire) != previous
            || h.ack.load(Ordering::Acquire) != previous
            || h.reply.load(Ordering::Relaxed)
                != if previous == 0 {
                    0
                } else {
                    response(job.cookie, previous)
                }
        {
            return None;
        }
    }
    for job in jobs.iter().flatten() {
        let h = handshake(job);
        h.command
            .store(command(job.cookie, generation), Ordering::Relaxed);
        h.generation.store(generation, Ordering::Release);
    }
    for job in jobs.iter_mut().flatten() {
        send_ipi(gic, job.target, job.mask?, job.sender)?;
        job.sent = true;
    }
    let start = counter();
    let budget = frequency().checked_mul(
        if cfg!(feature = "arm-secondary-child-pmm-probe") && generation == 2 {
            4
        } else {
            2
        },
    )?;
    for _ in 0..2_000_000 {
        let mut complete = true;
        for job in jobs.iter_mut().flatten() {
            let state = job.poll(method)?;
            if state != 0 && !(generation == MAILBOX_ROUNDS && job.phase == Phase::Off) {
                return None;
            }
            let h = handshake(job);
            match h.ack.load(Ordering::Acquire) {
                ack if ack == generation => {
                    if h.reply.load(Ordering::Relaxed) != response(job.cookie, generation)
                        || h.generation.load(Ordering::Acquire) != generation
                    {
                        return None;
                    }
                }
                ack if ack == generation - 1 && job.phase == Phase::Submitted => complete = false,
                _ => return None,
            }
        }
        if complete {
            return Some(());
        }
        if counter().wrapping_sub(start) >= budget {
            return None;
        }
        local_irq::relax();
    }
    None
}

pub(super) fn prove_rounds(
    jobs: &mut [Option<Job<'_>>],
    method: Conduit,
    gic: SecondaryGic,
    count: usize,
    uart: &mut impl Write,
) -> Option<()> {
    for generation in 1..=MAILBOX_ROUNDS {
        round(jobs, method, gic, generation)?;
        #[cfg(feature = "arm-secondary-tlbi-probe")]
        if generation < MAILBOX_ROUNDS {
            // Each AP locally broke (gen1), or made (gen2), its exact
            // privately owned probe leaf before Release ACK. The BSP
            // issues actual inner-shareable broadcast invalidation only
            // after every ACK, never remote-mutating those table roots.
            unsafe {
                asm!(
                    "dsb sy",
                    "tlbi vmalle1is",
                    "dsb sy",
                    "isb",
                    options(nostack)
                );
            }
            writeln!(uart,"[Green Tea] ARM AP TLBI: generation={} all {} AP-local leaf edits acknowledged; BSP VMALLE1IS complete",generation,count).ok()?;
        }
        writeln!(
            uart,
            "[Green Tea] ARM AP mailbox: generation={} coherent per-AP commands and {} hardware-directed SGI1 ACK/replies; preceding generation retired",
            generation, count
        ).ok()?;
    }
    Some(())
}
pub(super) fn valid_snapshot(snapshot: &Context, cookie: u64) -> bool {
    #[cfg(feature = "arm-secondary-tlbi-probe")]
    {
        if snapshot.probe_va != secondary_mmu::PROBE_HIGH as u64
            || snapshot.probe_checks != 7
            || snapshot.probe_fault_stage != 2
            || snapshot.probe_fault_far != snapshot.probe_va
            || (snapshot.probe_fault_esr >> 26) & 0x3f != 0x25
            || snapshot.probe_fault_esr & 0x3c != 4
            || snapshot.probe_fault_esr & ((1 << 6) | (1 << 10)) != 0
            || snapshot.probe_old_pa == snapshot.probe_new_pa
            || snapshot.probe_retire_state != 3
        {
            return false;
        }
    }
    snapshot.mailbox_rounds == MAILBOX_ROUNDS
        && snapshot.mailbox_completed == MAILBOX_ROUNDS
        && snapshot.mailbox_irqs == MAILBOX_ROUNDS
        && snapshot.mailbox_digest == digest(cookie, MAILBOX_ROUNDS)
}

/// Real duplicate-generation delivery after one completed command. The BSP
/// deliberately sends another SGI1 without changing the generation or
/// payload, so the AP must acknowledge the hardware interrupt but never
/// execute/publish a second response or start its final local timer.
#[allow(clippy::too_many_arguments)]
pub(super) fn prove_replay(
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
            false,
            None,
        ) else {
            release_unsubmitted(&mut jobs, pool, kernel)?;
            return None;
        };
        jobs[index] = Some(job);
    }
    if !independent(&jobs) {
        release_unsubmitted(&mut jobs, pool, kernel)?;
        return None;
    }
    let submitted = jobs
        .iter_mut()
        .flatten()
        .all(|job| job.submit(method, entry).is_some());
    let mut qualified = submitted
        && all_ready(&mut jobs, method, gic)
        && round(&mut jobs, method, gic, 1).is_some();
    if qualified {
        // Deliberately replay generation 1 without a new publication.
        for job in jobs.iter_mut().flatten() {
            if job.poll(method) != Some(0)
                || send_ipi(gic, job.target, job.mask.unwrap_or(u64::MAX), job.sender).is_none()
            {
                qualified = false;
            }
        }
    }
    if !wait_all_off(&mut jobs, method) {
        core::mem::forget(jobs);
        writeln!(uart,"[ARM-SECONDARY-FAIL] AP mailbox replay OFF not confirmed; all group resources retained").ok()?;
        return None;
    }
    let timer_bit = 1u64 << gic.timer_intid;
    let mci = (1 << 0) | (1 << 2) | (1 << 12);
    for slot in &mut jobs {
        let job = slot.take()?;
        let cookie = job.cookie;
        let target = job.target;
        let phase = job.phase;
        let roots = job.root_pair;
        // Actual coherent slot retains only the original command/reply.
        // No HHDM alias; the AP is OFF and owns no future writes.
        {
            let h = handshake(&job);
            qualified &= h.generation.load(Ordering::Acquire) == 1
                && h.ack.load(Ordering::Acquire) == 1
                && h.command.load(Ordering::Relaxed) == command(cookie, 1)
                && h.reply.load(Ordering::Relaxed) == response(cookie, 1);
        }
        let phys = job.arena.as_usize();
        let result = job.result;
        let sender = job.sender;
        let Some(snapshot) = job.retire(pool, kernel)? else {
            qualified = false;
            continue;
        };
        let token_id = snapshot.ipi_token & if gic.kind == 2 { 0x3ff } else { 0x00ff_ffff };
        let valid = phase == Phase::Off
            && result == 0
            && snapshot.state == 0x10a
            && snapshot.magic == MAGIC
            && snapshot.target == target
            && snapshot.observed_affinity == target
            && snapshot.observed_sp as usize == phys + 2 * PAGE_SIZE
            && snapshot.observed_tpidr as usize == phys
            && snapshot.ap_checks == 0x3f
            && (
                snapshot.observed_low as usize,
                snapshot.observed_high as usize,
            ) == roots
            && snapshot.observed_ap_sctlr & mci == mci
            && snapshot.after_ap_sctlr & mci == 0
            && token_id == 1
            && (gic.kind != 2 || (snapshot.ipi_token >> 10) & 7 == sender)
            && snapshot.ipi_elapsed > 0
            && snapshot.ipi_elapsed < budget
            && snapshot.mailbox_rounds == MAILBOX_ROUNDS
            && snapshot.mailbox_completed == 1
            && snapshot.mailbox_irqs == 2
            && snapshot.mailbox_digest == digest(cookie, 1)
            && snapshot.token == u64::MAX
            && snapshot.elapsed == 0
            && snapshot.returned_cookie == 0
            && snapshot.enabled_before & timer_bit != 0
            && snapshot.enabled_after & timer_bit == 0;
        #[cfg(feature = "arm-secondary-async-irq-probe")]
        let valid = valid && async_irq_witness(&snapshot, 2);
        #[cfg(feature = "arm-secondary-rust-service-probe")]
        let valid = valid && rust_service_witness(&snapshot, 1, 1);
        qualified &= valid;
        if !valid {
            writeln!(uart,"[ARM-SECONDARY-FAIL] AP mailbox replay affinity={:#x} state={:#x} irq={} completed={} digest={:#x} token={:#x}",target,snapshot.state,snapshot.mailbox_irqs,snapshot.mailbox_completed,snapshot.mailbox_digest,snapshot.ipi_token).ok()?;
        }
    }
    if !qualified || pool.available_memory() != before {
        return None;
    }
    writeln!(uart,"[Green Tea] ARM AP mailbox replay: two real SGI1 deliveries per AP, duplicate generation rejected after one ACK, no timer/second reply, both OFF and exact PMM reclaim").ok()
}

/// Two real APs break their dedicated privately owned leaves and report
/// generation 1. Issue the actual BSP TLBI then withhold generation 2.
/// Both time out; only after strict OFF may BSP observe the invalid
/// descriptor and restore the old recorded mapping for owner retirement.
#[cfg(feature = "arm-secondary-tlbi-probe")]
#[allow(clippy::too_many_arguments)]
pub(super) fn prove_broken_abort(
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
    let budget = frequency();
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
            None,
        ) else {
            release_unsubmitted(&mut jobs, pool, kernel)?;
            return None;
        };
        jobs[index] = Some(job);
    }
    if !independent(&jobs) {
        release_unsubmitted(&mut jobs, pool, kernel)?;
        return None;
    }
    let submitted = jobs
        .iter_mut()
        .flatten()
        .all(|job| job.submit(method, entry).is_some());
    let mut qualified = submitted
        && all_ready(&mut jobs, method, gic)
        && round(&mut jobs, method, gic, 1).is_some();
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
    }
    // Never publish or send generation 2.
    if !wait_all_off(&mut jobs, method) {
        core::mem::forget(jobs);
        writeln!(
            uart,
            "[ARM-SECONDARY-FAIL] AP TLBI broken abort OFF not confirmed; group retained"
        )
        .ok()?;
        return None;
    }
    for slot in &mut jobs {
        let job = slot.take()?;
        let cookie = job.cookie;
        let result = job.result;
        let target = job.target;
        let roots = job.root_pair;
        let phase = job.phase;
        let sender = job.sender;
        {
            let h = handshake(&job);
            qualified &= h.generation.load(Ordering::Acquire) == 1
                && h.ack.load(Ordering::Acquire) == 1
                && h.reply.load(Ordering::Relaxed) == response(cookie, 1);
        }
        let Some(snapshot) = job.retire(pool, kernel)? else {
            qualified = false;
            continue;
        };
        let token_id = snapshot.ipi_token & if gic.kind == 2 { 0x3ff } else { 0x00ff_ffff };
        let valid = phase == Phase::Off
            && result == 0
            && snapshot.state == 0x109
            && snapshot.observed_affinity == target
            && snapshot.ap_checks == 0x3f
            && (
                snapshot.observed_low as usize,
                snapshot.observed_high as usize,
            ) == roots
            && token_id == 1
            && (gic.kind != 2 || (snapshot.ipi_token >> 10) & 7 == sender)
            && snapshot.ipi_wait_ticks == budget
            && snapshot.ipi_elapsed >= budget
            && snapshot.mailbox_completed == 1
            && snapshot.mailbox_irqs == 1
            && snapshot.mailbox_digest == digest(cookie, 1)
            && snapshot.probe_checks == 1
            && snapshot.probe_fault_stage == 0
            && snapshot.probe_retire_state == 2
            && snapshot.token == u64::MAX
            && snapshot.elapsed == 0
            && snapshot.returned_cookie == 0
            && snapshot.after_ap_sctlr & ((1 << 0) | (1 << 2) | (1 << 12)) == 0
            && snapshot.enabled_after & (1u64 << gic.timer_intid) == 0;
        #[cfg(feature = "arm-secondary-async-irq-probe")]
        let valid = valid && async_irq_witness(&snapshot, 1);
        #[cfg(feature = "arm-secondary-rust-service-probe")]
        let valid = valid && rust_service_witness(&snapshot, 1, 0);
        qualified &= valid;
        if !valid {
            writeln!(uart,"[ARM-SECONDARY-FAIL] AP TLBI broken abort affinity={:#x} state={:#x} checks={} returned-leaf={} irqs={} completed={}",target,snapshot.state,snapshot.probe_checks,snapshot.probe_retire_state,snapshot.mailbox_irqs,snapshot.mailbox_completed).ok()?;
        }
    }
    if !qualified || pool.available_memory() != before {
        return None;
    }
    writeln!(uart,"[Green Tea] ARM AP TLBI broken abort: 2 actual breaks, broadcast TLBI, withheld make command, counter timeout, both OFF with invalid leaf observed and exact reclamation").ok()
}
