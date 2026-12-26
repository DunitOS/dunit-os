//! Optional bootstrap qualification of two *actual* external native
//! executables in two simultaneously allocated isolated roots. No Process
//! records, public ARM scheduler, new syscall IDs or app policy.
use super::{
    archive_handoff,
    early_irq::Watchdog,
    mmu::{self, Mmu, Probe, UserAccess},
    user_space::{
        UserAddressSpace, GUARD_START, MAX_IMAGE_BYTES, STACK_START, STACK_TOP, USER_END,
        USER_START,
    },
};
use crate::{
    arch::vectors::{self, ExceptionFrame, TrapKind},
    elf_decoder::{Architecture, ElfDecoder, PF_W},
    native_call::{numbers::Syscall, CallSite},
    pmm_pool::PhysicalMemoryManager,
    runnable_queue::{ReadyPreference, RunnableQueue},
    task_context::UserControlContext,
};
use core::fmt::Write;
use limine::memory_map::Entry;

const SLOTS: usize = 2;
const SLICE_MS: u64 = 5;
const MAX_SLICES: usize = 256;

struct Job<'a> {
    space: Option<UserAddressSpace<'a>>,
    frame: Option<ExceptionFrame>,
    data_va: usize,
    data_addr: usize,
    data_pa: usize,
    stack_pa: usize,
    last_marker: u64,
    first_yield_marker: Option<u64>,
    expected_exit: u64,
    yields: u32,
    irqs: u32,
    after_yield_irqs: u32,
    witness_irqs: u32,
    returns: u32,
}

fn read_marker(space: &UserAddressSpace<'_>, addr: usize) -> Option<u64> {
    // The test ELF has exactly one eight-byte writable BSS object. Read
    // the actual validated segment through the checked inactive-root copy
    // path; never rewrite either guest's sentinel from the kernel.
    let mut bytes = [0u8; 8];
    space.copy_from_user(addr, &mut bytes)?;
    Some(u64::from_le_bytes(bytes))
}

impl<'a> Job<'a> {
    fn new(
        data: &[u8],
        pool: &'a PhysicalMemoryManager,
        hhdm: usize,
        expected_exit: u64,
    ) -> Option<Self> {
        let decoder = ElfDecoder::parse(data, Architecture::Aarch64).ok()?;
        let plan = decoder
            .bounded_static_plan(
                USER_START..USER_END,
                STACK_START..STACK_TOP,
                MAX_IMAGE_BYTES,
            )
            .ok()?;
        let mut data = None;
        for segment in plan.segments() {
            let segment = segment.ok()?;
            if segment.flags & PF_W != 0 {
                // Private fixture contract, not general ELF admission:
                // one unique initialized-zero, eight-byte writable object.
                if data.is_some() || !segment.bytes.is_empty() || segment.memory_size != 8 {
                    return None;
                }
                data = Some((segment.pages.start, segment.start));
            }
        }
        let (data_va, data_addr) = data?;
        let space = unsafe { UserAddressSpace::load_static(pool, hhdm, &plan)? };
        let (data_pa, data_access) = space.page(data_va)?;
        let (stack_pa, stack_access) = space.page(STACK_TOP - 4096)?;
        if data_access != UserAccess::ReadWrite
            || stack_access != UserAccess::ReadWrite
            || space.page(plan.entry())?.1 != UserAccess::ReadExecute
            || space.page(GUARD_START).is_some()
            || space.page(super::early_uart::VA).is_some()
        {
            return None;
        }
        let last_marker = read_marker(&space, data_addr)?;
        if last_marker != 0 {
            return None;
        }
        Some(Self {
            space: Some(space),
            frame: Some(ExceptionFrame::new_user(plan.entry(), STACK_TOP, [0; 6])),
            data_va,
            data_addr,
            data_pa,
            stack_pa,
            last_marker,
            first_yield_marker: None,
            expected_exit,
            yields: 0,
            irqs: 0,
            after_yield_irqs: 0,
            witness_irqs: 0,
            returns: 0,
        })
    }
}

impl vectors::SwitchResources for Job<'_> {
    fn root_and_frame(&mut self) -> Option<(usize, &mut ExceptionFrame)> {
        Some((self.space.as_ref()?.root(), self.frame.as_mut()?))
    }
}

/// Optional pair, both required if either label is present. The bootloader
/// provides actual ELF bytes; the default feature-off kernel never enters
/// this module.
pub(super) fn run(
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
    let pair = match (get(b"dunit-el0-switch-a")?, get(b"dunit-el0-switch-b")?) {
        (None, None) => return Some(()),
        (Some(a), Some(b)) if a != b => [a, b],
        _ => return None,
    };
    let mut session = vectors::SwitchSession::acquire()?;
    let mut queue = RunnableQueue::new();
    queue.try_reserve_limit(SLOTS)?;
    let before = pool.available_memory();
    let jobs = [
        Job::new(pair[0], pool, hhdm, 51)?,
        Job::new(pair[1], pool, hhdm, 52)?,
    ];
    let root_a = jobs[0].space.as_ref()?.root();
    let root_b = jobs[1].space.as_ref()?.root();
    if root_a == root_b
        || jobs[0].data_va != jobs[1].data_va
        || jobs[0].data_addr != jobs[1].data_addr
        || jobs[0].data_pa == jobs[1].data_pa
        || jobs[0].stack_pa == jobs[1].stack_pa
        || jobs.iter().any(|j| j.stack_pa == j.data_pa)
    {
        return None;
    }
    writeln!(uart,"[Green Tea] ARM two native roots: TTBR0={:#x}/{:#x} same data+stack VA, distinct writable PA",root_a,root_b).ok()?;
    // The registry consumes actual resources before they become runnable.
    let mut execution = session.scope();
    let [a, b] = jobs;
    let ids = [execution.prepare(a)?, execution.prepare(b)?];
    if ids[0] == ids[1] {
        return None;
    }
    writeln!(
        uart,
        "[Green Tea] ARM task registry prepared: id={}/{} roots={:#x}/{:#x}",
        ids[0].raw(),
        ids[1].raw(),
        root_a,
        root_b
    )
    .ok()?;
    for id in ids {
        if execution.ready(id) || execution.exit_snapshot(id).is_some() {
            return None;
        }
        execution.publish_prepared(id)?;
        queue.try_enqueue_bounded(id, ReadyPreference::default(), SLOTS)?;
    }

    let mut remaining = SLOTS;
    let mut last_id = None;
    let mut handoffs = 0u32;
    // Preserve native witness counters after the registry destroys each
    // real root/CPU frame; never retain an artificial live Job after exit.
    let mut reports = [(0u32, 0u32, 0u32, 0u32, 0u32, 0u32, 0u64); SLOTS];
    for _ in 0..MAX_SLICES {
        if remaining == 0 {
            break;
        }
        let selected = queue.next_candidate(0, None)?;
        let id = selected.id;
        let slot = ids.iter().position(|key| *key == id)?;
        if !execution.ready(id)
            || !queue.contains(selected)
            || !queue.remove_candidate(selected)
            || queue.contains(selected)
        {
            return None;
        }
        if let Some(previous) = last_id {
            if remaining == SLOTS && previous == id {
                return None;
            }
            if previous != id {
                handoffs = handoffs.checked_add(1)?;
            }
        }
        last_id = Some(id);
        {
            let job = execution.resources(id)?;
            let space = job.space.as_ref()?;
            let frame = job.frame.as_ref()?;
            if read_marker(space, job.data_addr)? != job.last_marker
                || space.page(frame.elr as usize)?.1 != UserAccess::ReadExecute
                || space.page((frame.sp_el0 as usize).checked_sub(1)?)?.1 != UserAccess::ReadWrite
            {
                return None;
            }
        }
        let timer = Watchdog::arm_slice(SLICE_MS)?;
        let trap = unsafe { vectors::run_el0_switch(&mut execution, id, kernel.root())? };
        if ids.iter().any(|&other| execution.ready(other)) {
            return None;
        }
        let job = execution.returned_resources_mut(id)?;
        let space = job.space.as_ref()?;
        let frame = job.frame.as_mut()?;
        job.returns = job.returns.checked_add(1)?;
        let mut exited = None;
        match trap {
            TrapKind::Irq => {
                timer.consume_irq(frame)?;
                job.irqs = job.irqs.checked_add(1)?;
                if job.yields == 1 {
                    job.after_yield_irqs = job.after_yield_irqs.checked_add(1)?;
                    if frame.switch_register_witness(job.first_yield_marker?) {
                        job.witness_irqs = job.witness_irqs.checked_add(1)?;
                    }
                }
            }
            TrapKind::Sync => {
                let call =
                    CallSite::arm_svc(frame.esr, frame.spsr, frame.elr, frame.sp_el0, &frame.x)?;
                if space.page(call.instruction_pc as usize)?.1 != UserAccess::ReadExecute {
                    return None;
                }
                match call.call.decode() {
                    Some(Syscall::Yield) if job.yields < 2 => {
                        frame.set_result_bits(0);
                        job.yields += 1;
                        if job.first_yield_marker.is_none() {
                            let marker = read_marker(space, job.data_addr)?;
                            if marker == 0 {
                                return None;
                            }
                            job.first_yield_marker = Some(marker);
                        }
                    }
                    Some(Syscall::Exit) if call.call.args()[0] == job.expected_exit => {
                        if job.yields != 2 || job.after_yield_irqs == 0 || job.witness_irqs == 0 {
                            writeln!(uart,"[ARM-SWITCH-FAIL] slot={} exit without both yields and live-register timer witness",slot).ok()?;
                            return None;
                        }
                        exited = Some(i32::try_from(call.call.args()[0]).ok()?);
                    }
                    _ => {
                        writeln!(
                            uart,
                            "[ARM-SWITCH-FAIL] slot={} svc number={} result={:#x}",
                            slot,
                            call.call.number(),
                            call.call.args()[0]
                        )
                        .ok()?;
                        return None;
                    }
                }
            }
            _ => {
                writeln!(
                    uart,
                    "[ARM-SWITCH-FAIL] slot={} unexpected trap {:?}",
                    slot, trap
                )
                .ok()?;
                return None;
            }
        }
        job.last_marker = read_marker(space, job.data_addr)?;
        if let Some(code) = exited {
            let first = job.first_yield_marker?;
            if job.last_marker != !first {
                return None;
            }
            let stats = (
                job.yields,
                job.irqs,
                job.after_yield_irqs,
                job.witness_irqs,
                job.returns,
                job.yields.checked_add(job.irqs)?.checked_add(1)?,
                first,
            );
            execution.close_selected(id, code)?;
            // Dead is not yet a report: frame/root still pinned until the
            // registry's actual resource retirement, not a caller assertion.
            if execution.exit_snapshot(id).is_some() || execution.consume_exit(id).is_some() {
                return None;
            }
            drop(timer);
            let report = execution.finish_retirement(id)?;
            if report.id != id
                || report.code != code
                || report.lifecycle.returns != stats.4
                || report.lifecycle.resumes.checked_add(1)? != report.lifecycle.returns
                || stats.5 != report.lifecycle.returns
                || execution.exit_snapshot(id) != Some(report)
                || execution.exit_snapshot(id) != Some(report)
                || execution.consume_exit(id) != Some(report)
                || execution.consume_exit(id).is_some()
                || execution.resources(id).is_some()
                || execution.ready(id)
            {
                return None;
            }
            writeln!(uart,"[Green Tea] ARM task registry retired: id={} actual Exit({}), result consumed after backing cleanup",id.raw(),code).ok()?;
            reports[slot] = stats;
            remaining -= 1;
        } else {
            drop(timer);
            execution.publish_ready(id)?;
            queue.try_enqueue_bounded(id, ReadyPreference::default(), SLOTS)?;
        }
    }
    if remaining != 0
        || !execution.retired()
        || queue.len() != 0
        || reports[0].6 == reports[1].6
        || handoffs < 3
        || pool.available_memory() != before
    {
        return None;
    }
    writeln!(uart,"[Green Tea] ARM native task registry: 2 kernel identities, actual roots/frames owned; Prepared/Ready/Running/Dead/Reaped, one-shot exit, stale identities rejected").ok()?;
    writeln!(uart,
        "[Green Tea] ARM two-root native switches: yields={}/{} timer IRQs={}/{} post-yield={}/{} register-witness={}/{} handoffs={} returns={}/{}; GPR/SIMD/TLS/RAM Exit(51/52), PMM reclaimed; no scheduler",
        reports[0].0,reports[1].0,reports[0].1,reports[1].1,reports[0].2,reports[1].2,reports[0].3,reports[1].3,handoffs,reports[0].4,reports[1].4,
    ).ok()
}

#[path = "sleep_smoke.rs"]
mod sleep_smoke;
pub(super) use sleep_smoke::run as run_sleep;
