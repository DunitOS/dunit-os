//! Native private Sleep admission using the same exact wait registry as the
//! timer qualification and x86 scheduler. The finite two-root dispatcher is
//! a proof owner, not a Process/scheduler or an ARM public syscall service.
use super::{read_marker, Job, Mmu, SLOTS};
use crate::{
    arch::vectors::{self, SwitchScope, TrapKind},
    bootstrap::{
        archive_handoff,
        early_irq::WaitTimer,
        mmu::{self, Probe, UserAccess},
    },
    clock::{
        self,
        arm_wait::{self, Admission, Wait},
        Deadline,
    },
    native_call::{
        numbers::{Syscall, EFAULT},
        CallSite,
    },
    native_services,
    pmm_pool::PhysicalMemoryManager,
    runnable_queue::{ReadyPreference, RunnableQueue},
    task_context::UserControlContext,
    task_identity::TaskIdentity,
    user_vm::UserBounds,
};
use core::fmt::Write;
use limine::memory_map::Entry;

const MAX_STEPS: usize = 512;
const QUANTUM_MS: u64 = 5;
const MAX_SLEEP_MS: u64 = 500;
const SLICE_TOKEN: u64 = 0; // kernel task identities are nonzero

#[derive(Clone, Copy)]
struct Pending {
    generation: u64,
    deadline: u64,
}

fn register(token: u64, ms: u64) -> Option<Pending> {
    let deadline = Deadline::after_ms(ms).at_ns();
    let Admission::Registered(generation) = arm_wait::register(
        Wait {
            token,
            deadline_ns: deadline,
        },
        arm_wait::checkpoint()?,
    )?
    else {
        return None;
    };
    Some(Pending {
        generation,
        deadline,
    })
}

struct Proof {
    waits: [Option<Pending>; SLOTS],
    last_wake: [Option<u64>; SLOTS],
    blocked: [u32; SLOTS],
    woke: [u32; SLOTS],
    clocks: [u32; SLOTS],
    zero_sleep: [u32; SLOTS],
    other_entries: [u32; SLOTS],
    idle_irqs: u32,
    slice_irqs: u32,
    live_wakes: u32,
    delivered: u32,
}

impl Proof {
    fn new() -> Self {
        Self {
            waits: [None; SLOTS],
            last_wake: [None; SLOTS],
            blocked: [0; SLOTS],
            woke: [0; SLOTS],
            clocks: [0; SLOTS],
            zero_sleep: [0; SLOTS],
            other_entries: [0; SLOTS],
            idle_irqs: 0,
            slice_irqs: 0,
            live_wakes: 0,
            delivered: 0,
        }
    }

    /// Only after real GIC ACK/EOI, consume the registry-selected exact
    /// generation. No deadline polling or user register result can wake a
    /// task. Returned hardware admission was released when Blocked became
    /// visible; the saved frame/root remains owned until wake/retirement.
    fn consume(
        &mut self,
        execution: &mut SwitchScope<'_, Job<'_>>,
        queue: &mut RunnableQueue<TaskIdentity>,
        ids: &[TaskIdentity; SLOTS],
        slice: Option<Pending>,
        uart: &mut impl Write,
    ) -> Option<()> {
        self.delivered = self.delivered.checked_add(1)?;
        let mut matched_slice = false;
        while let Some(event) = arm_wait::take_ready() {
            if clock::monotonic_ns() < event.entry.deadline_ns {
                return None;
            }
            if event.entry.token == SLICE_TOKEN {
                let pending = slice?;
                if matched_slice
                    || pending.generation != event.generation
                    || pending.deadline != event.entry.deadline_ns
                {
                    return None;
                }
                matched_slice = true;
                self.slice_irqs = self.slice_irqs.checked_add(1)?;
                continue;
            }

            let slot = ids.iter().position(|id| id.raw() == event.entry.token)?;
            let id = ids[slot];
            let pending = self.waits.get_mut(slot)?.take()?;
            if pending.generation != event.generation
                || pending.deadline != event.entry.deadline_ns
                || !execution.blocked(id, pending.generation)
                || execution.ready(id)
                || arm_wait::cancel(pending.generation)?
            {
                return None;
            }
            let job = execution.blocked_resources_mut(id, pending.generation)?;
            if read_marker(job.space.as_ref()?, job.data_addr)? != job.last_marker {
                return None;
            }
            // Sleep returns success only on this actual completion. A
            // blocked frame is not writable by userspace or another job.
            job.frame.as_mut()?.set_result_bits(0);
            execution.wake(id, pending.generation)?;
            if execution.wake(id, pending.generation).is_some() || !execution.ready(id) {
                return None;
            }
            writeln!(
                uart,
                "[Green Tea] ARM real deadline wake: slot={} generation={} deadline={} observed={}",
                slot,
                pending.generation,
                pending.deadline,
                clock::monotonic_ns()
            )
            .ok()?;
            if slice.is_some() {
                self.live_wakes = self.live_wakes.checked_add(1)?;
            }
            self.last_wake[slot] = Some(pending.generation);
            self.woke[slot] = self.woke[slot].checked_add(1)?;
            queue.try_enqueue_bounded(id, ReadyPreference::default(), SLOTS)?;
        }
        // A sleeping task may reach its deadline before this quantum.
        // The actual IRQ still caused handback. Cancel the unused quantum
        // by generation rather than allowing a stale completion later.
        if let Some(slice) = slice {
            if arm_wait::cancel(slice.generation)? == matched_slice {
                return None;
            }
        }
        Some(())
    }
}

pub(crate) fn run(
    entries: &[&Entry],
    pool: &PhysicalMemoryManager,
    kernel: &Mmu<'_>,
    hhdm: usize,
    uart: &mut impl Write,
) -> Option<()> {
    let get = |label: &[u8]| {
        archive_handoff::probe_module(label, entries, hhdm, |va, pa, len| {
            mmu::translated(va, pa, len, Probe::El1Read)
        })
        .ok()
    };
    let pair = match (get(b"dunit-el0-sleep-a")?, get(b"dunit-el0-sleep-b")?) {
        (None, None) => return Some(()),
        (Some(a), Some(b)) if a != b => [a, b],
        _ => return None,
    };
    let mut session = vectors::SwitchSession::acquire()?;
    let mut queue = RunnableQueue::new();
    queue.try_reserve_limit(SLOTS)?;
    let before = pool.available_memory();
    let jobs = [
        Job::new(pair[0], pool, hhdm, 53)?,
        Job::new(pair[1], pool, hhdm, 54)?,
    ];
    let roots = [
        jobs[0].space.as_ref()?.root(),
        jobs[1].space.as_ref()?.root(),
    ];
    if roots[0] == roots[1]
        || jobs[0].data_va != jobs[1].data_va
        || jobs[0].data_pa == jobs[1].data_pa
        || jobs[0].stack_pa == jobs[1].stack_pa
    {
        return None;
    }
    writeln!(
        uart,
        "[Green Tea] ARM sleep native roots: TTBR0={:#x}/{:#x} independent writable pages",
        roots[0], roots[1]
    )
    .ok()?;
    // Destruction order: close admission first, retire timer registrations
    // and hardware second, free contexts/backing third, then CPU gate.
    let timer = WaitTimer::begin()?;
    let mut execution = session.scope();
    let [a, b] = jobs;
    let ids = [execution.prepare(a)?, execution.prepare(b)?];
    if ids[0] == ids[1] {
        return None;
    }
    writeln!(
        uart,
        "[Green Tea] ARM sleep task registry: id={}/{} roots={:#x}/{:#x}",
        ids[0].raw(),
        ids[1].raw(),
        roots[0],
        roots[1]
    )
    .ok()?;
    let mut stats = Proof::new();
    for id in ids {
        if execution.ready(id) {
            return None;
        }
        execution.publish_prepared(id)?;
        queue.try_enqueue_bounded(id, ReadyPreference::default(), SLOTS)?;
    }
    let mut remaining = SLOTS;
    let mut reports = [(0u32, 0u32, 0u32, 0u64); SLOTS];

    for _ in 0..MAX_STEPS {
        if remaining == 0 {
            break;
        }
        let Some(selected) = queue.next_candidate(0, None) else {
            // Every live job really owns a wait. No fake runnable job to
            // poll its deadline, no fabricated wake from elapsed time.
            if queue.len() != 0
                || stats.waits.iter().flatten().count() != remaining
                || ids.iter().any(|&id| execution.ready(id))
            {
                return None;
            }
            timer.wait_irq()?;
            stats.idle_irqs = stats.idle_irqs.checked_add(1)?;
            stats.consume(&mut execution, &mut queue, &ids, None, uart)?;
            continue;
        };
        let id = selected.id;
        let slot = ids.iter().position(|key| *key == id)?;
        if !execution.ready(id)
            || stats.waits[slot].is_some()
            || !queue.remove_candidate(selected)
            || queue.contains(selected)
        {
            return None;
        }
        let other = 1 - slot;
        if let Some(wait) = stats.waits[other] {
            if !execution.blocked(ids[other], wait.generation) {
                return None;
            }
            if stats.other_entries[other] == 0 {
                writeln!(
                    uart,
                    "[Green Tea] ARM native peer runs: slot={} while slot={} blocked generation={}",
                    slot, other, wait.generation
                )
                .ok()?;
            }
            stats.other_entries[other] = stats.other_entries[other].checked_add(1)?;
        }

        {
            let job = execution.resources(id)?;
            let space = job.space.as_ref()?;
            let frame = job.frame.as_ref()?;
            if space.root() != roots[slot]
                || read_marker(space, job.data_addr)? != job.last_marker
                || space.page(frame.elr as usize)?.1 != UserAccess::ReadExecute
                || space.page((frame.sp_el0 as usize).checked_sub(1)?)?.1 != UserAccess::ReadWrite
            {
                return None;
            }
        }
        let slice = register(SLICE_TOKEN, QUANTUM_MS)?;
        if !timer.program()? {
            return None;
        }
        let trap = unsafe { vectors::run_el0_switch(&mut execution, id, kernel.root())? };
        if ids.iter().any(|&id| execution.ready(id)) {
            return None;
        }
        let job = execution.returned_resources_mut(id)?;
        let space = job.space.as_mut()?;
        let frame = job.frame.as_mut()?;
        job.returns = job.returns.checked_add(1)?;
        job.last_marker = read_marker(space, job.data_addr)?;
        if trap == TrapKind::Irq {
            timer.consume_irq(frame)?;
            job.irqs = job.irqs.checked_add(1)?;
            execution.publish_ready(id)?;
            queue.try_enqueue_bounded(id, ReadyPreference::default(), SLOTS)?;
            stats.consume(&mut execution, &mut queue, &ids, Some(slice), uart)?;
            continue;
        }
        if trap != TrapKind::Sync || !arm_wait::cancel(slice.generation)? {
            return None;
        }
        let call = CallSite::arm_svc(frame.esr, frame.spsr, frame.elr, frame.sp_el0, &frame.x)?;
        if space.page(call.instruction_pc as usize)?.1 != UserAccess::ReadExecute {
            return None;
        }
        let args = call.call.args();
        match call.call.decode() {
            Some(Syscall::Sleep) if args[0] == 0 => {
                frame.set_result_bits(0);
                stats.zero_sleep[slot] = stats.zero_sleep[slot].checked_add(1)?;
            }
            Some(Syscall::Sleep) if args[0] <= MAX_SLEEP_MS => {
                let pending = register(id.raw(), args[0])?;
                if job.last_marker == 0 || stats.waits[slot].is_some() {
                    return None;
                }
                if let Some(first) = job.first_yield_marker {
                    if first != job.last_marker {
                        return None;
                    }
                } else {
                    job.first_yield_marker = Some(job.last_marker);
                }
                execution.publish_blocked(id, pending.generation)?;
                if execution.ready(id) {
                    return None;
                }
                if let Some(old) = stats.last_wake[slot] {
                    if execution.wake(id, old).is_some() || arm_wait::cancel(old)? {
                        return None;
                    }
                }
                writeln!(uart,"[Green Tea] ARM native Sleep blocked: slot={} generation={} duration-ms={} deadline={} owner={}",slot,pending.generation,args[0],pending.deadline,id.raw()).ok()?;
                stats.waits[slot] = Some(pending);
                stats.blocked[slot] = stats.blocked[slot].checked_add(1)?;
                continue;
            }
            Some(Syscall::ClockGetTime) => {
                let result = native_services::clock_gettime(
                    args[0],
                    args[1],
                    |address, len| {
                        UserBounds::new(super::USER_START)
                            .span(usize::try_from(address).map_err(|_| EFAULT)?, len)
                            .map(|_| ())
                            .ok_or(EFAULT)
                    },
                    |address, bytes| {
                        space
                            .copy_to_user(usize::try_from(address).map_err(|_| EFAULT)?, bytes)
                            .ok_or(EFAULT)
                    },
                );
                if result != 0 {
                    return None;
                }
                stats.clocks[slot] = stats.clocks[slot].checked_add(1)?;
                frame.set_result_bits(0);
            }
            Some(Syscall::Yield) => {
                frame.set_result_bits(0);
                job.yields = job.yields.checked_add(1)?;
            }
            Some(Syscall::Exit) if args[0] == job.expected_exit => {
                if stats.blocked[slot] != stats.woke[slot]
                    || stats.waits[slot].is_some()
                    || job.last_marker != !job.first_yield_marker?
                {
                    return None;
                }
                let code = i32::try_from(args[0]).ok()?;
                let summary = (job.returns, job.yields, job.last_marker);
                execution.close_selected(id, code)?;
                if execution.exit_snapshot(id).is_some() || execution.consume_exit(id).is_some() {
                    return None;
                }
                let report = execution.finish_retirement(id)?;
                if report.id != id
                    || report.code != code
                    || report.lifecycle.returns != summary.0
                    || report.lifecycle.resumes.checked_add(1)? != report.lifecycle.returns
                    || execution.exit_snapshot(id) != Some(report)
                    || execution.consume_exit(id) != Some(report)
                    || execution.exit_snapshot(id).is_some()
                    || execution.consume_exit(id).is_some()
                    || execution.ready(id)
                    || execution.resources(id).is_some()
                {
                    return None;
                }
                reports[slot] = (
                    report.lifecycle.returns,
                    report.lifecycle.resumes,
                    summary.1,
                    summary.2,
                );
                writeln!(uart,"[Green Tea] ARM sleep task registry retired: id={} actual Exit({}), result consumed after backing cleanup",id.raw(),code).ok()?;
                remaining -= 1;
                continue;
            }
            _ => {
                writeln!(
                    uart,
                    "[ARM-SLEEP-FAIL] slot={} unexpected native call number={} arg0={:#x}",
                    slot,
                    call.call.number(),
                    args[0]
                )
                .ok()?;
                return None;
            }
        }
        execution.publish_ready(id)?;
        queue.try_enqueue_bounded(id, ReadyPreference::default(), SLOTS)?;
    }
    if remaining != 0
        || !execution.retired()
        || queue.len() != 0
        || stats.waits.iter().any(Option::is_some)
        || stats.blocked != [2, 1]
        || stats.woke != stats.blocked
        || stats.clocks[0] != 4
        || !(4..=35).contains(&stats.clocks[1])
        || stats.zero_sleep != [0, 1]
        || stats.other_entries[0] == 0
        || stats.idle_irqs == 0
        || stats.slice_irqs == 0
        || stats.live_wakes == 0
        || reports[1].2 != 1
        || reports[0].3 == reports[1].3
        || arm_wait::take_ready().is_some()
        || timer.program()?
    {
        return None;
    }
    let delivered = timer.finish()?;
    if delivered != stats.delivered || pool.available_memory() != before {
        return None;
    }
    writeln!(uart,"[Green Tea] ARM sleep task registry: typed identity wait tokens, Blocked/Ready and one-shot exit; actual resources reclaimed; no public PID").ok()?;
    writeln!(uart,
        "[Green Tea] ARM native blocked deadlines: Sleep blocks=2/1 wakes=2/1, other entries while A/B blocked={}/{}, real GIC IRQs={} quantum={} idle={} wake-during-peer={}, returns={}/{}; guest monotonic elapsed and RAM, Exit(53/54), stale generations rejected, PMM reclaimed; no scheduler",
        stats.other_entries[0],stats.other_entries[1],delivered,stats.slice_irqs,stats.idle_irqs,stats.live_wakes,reports[0].0,reports[1].0
    ).ok()
}
