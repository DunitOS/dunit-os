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

    // Session first, resources second, scope last: on an early failure the
    // scope closes every entry before backing drops, then the session
    // completes the fences and releases the sole CPU gate.
    let mut session = vectors::SwitchSession::acquire()?;
    let mut queue = RunnableQueue::new();
    queue.try_reserve_limit(SLOTS)?;
    let before = pool.available_memory();
    let mut jobs = [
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
    writeln!(uart, "[Green Tea] ARM two native roots: TTBR0={:#x}/{:#x} same data+stack VA, distinct writable PA", root_a, root_b).ok()?;
    let mut execution = session.scope();
    for slot in 0..SLOTS {
        if !execution.ready(slot) {
            return None;
        }
        queue.try_enqueue_bounded(slot, ReadyPreference::default(), SLOTS)?;
    }

    let mut remaining = SLOTS;
    let mut last_slot = None;
    let mut handoffs = 0u32;
    let mut reports = [(0u32, 0u32); SLOTS];
    for _ in 0..MAX_SLICES {
        if remaining == 0 {
            break;
        }
        let selected = queue.next_candidate(0, None)?;
        let slot = selected.id;
        if slot >= SLOTS
            || !execution.ready(slot)
            || !queue.contains(selected)
            || !queue.remove_candidate(selected)
            || queue.contains(selected)
        {
            return None;
        }
        if let Some(previous) = last_slot {
            if remaining == SLOTS && previous == slot {
                // Both are ready: the actual equal-preference queue must
                // alternate rather than reenter the same owner.
                return None;
            }
            if previous != slot {
                handoffs = handoffs.checked_add(1)?;
            }
        }
        last_slot = Some(slot);
        let job = &mut jobs[slot];
        let space = job.space.as_ref()?;
        let frame = job.frame.as_mut()?;
        if read_marker(space, job.data_addr)? != job.last_marker
            || space.page(frame.elr as usize)?.1 != UserAccess::ReadExecute
            || space.page((frame.sp_el0 as usize).checked_sub(1)?)?.1 != UserAccess::ReadWrite
        {
            return None;
        }
        let root = space.root();
        let timer = Watchdog::arm_slice(SLICE_MS)?;
        let trap =
            unsafe { vectors::run_el0_switch(&mut execution, slot, frame, root, kernel.root())? };
        // At this point the actual kernel TTBR0 has been restored but the
        // selected Returned ticket has not been released. No other owner
        // can enter until the trusted transition below.
        if (0..SLOTS).any(|other| execution.ready(other)) {
            return None;
        }
        job.returns = job.returns.checked_add(1)?;
        let mut exited = false;
        match trap {
            TrapKind::Irq => {
                timer.consume_irq(frame)?;
                job.irqs = job.irqs.checked_add(1)?;
                if job.yields == 1 {
                    job.after_yield_irqs = job.after_yield_irqs.checked_add(1)?;
                    // Captured before alternating roots: the user-side TLS
                    // and vector/GPR loop sentinels must actually be live,
                    // not merely checked after an unrelated timer expiry.
                    if frame.switch_register_witness(job.first_yield_marker?) {
                        job.witness_irqs = job.witness_irqs.checked_add(1)?;
                    }
                }
                // Do not change any returned user register on preemption.
            }
            TrapKind::Sync => {
                let call =
                    CallSite::arm_svc(frame.esr, frame.spsr, frame.elr, frame.sp_el0, &frame.x)?;
                if space.page(call.instruction_pc as usize)?.1 != UserAccess::ReadExecute {
                    return None;
                }
                match call.call.decode() {
                    Some(Syscall::Yield) if job.yields < 2 => {
                        // This existing native ABI returns success for the
                        // trusted private continuation. No general dispatcher
                        // is exposed. Ready will be published after handback.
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
                            writeln!(uart, "[ARM-SWITCH-FAIL] slot={} exit without both yields and live-register timer witness",slot).ok()?;
                            return None;
                        }
                        exited = true;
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

        if exited {
            if job.last_marker != !job.first_yield_marker? {
                return None;
            }
            execution.close_selected(slot)?;
            // Close admission before native context/backing teardown.
            drop(timer);
            drop(job.frame.take());
            drop(job.space.take());
            let report = execution.finish_retirement(slot)?;
            if report.returns != job.returns
                || report.resumes.checked_add(1)? != report.returns
                || job.yields.checked_add(job.irqs)?.checked_add(1)? != report.returns
            {
                return None;
            }
            reports[slot] = (report.returns, report.resumes);
            remaining -= 1;
        } else {
            // Stop/clear this slice before any other root may be activated.
            drop(timer);
            execution.publish_ready(slot)?;
            queue.try_enqueue_bounded(slot, ReadyPreference::default(), SLOTS)?;
        }
    }
    if remaining != 0
        || !execution.retired()
        || queue.len() != 0
        || jobs[0].first_yield_marker? == jobs[1].first_yield_marker?
        || handoffs < 3
        || pool.available_memory() != before
    {
        return None;
    }
    writeln!(uart,
        "[Green Tea] ARM two-root native switches: yields={}/{} timer IRQs={}/{} post-yield={}/{} register-witness={}/{} handoffs={} returns={}/{}; GPR/SIMD/TLS/RAM Exit(51/52), PMM reclaimed; no scheduler",
        jobs[0].yields,jobs[1].yields,jobs[0].irqs,jobs[1].irqs,
        jobs[0].after_yield_irqs,jobs[1].after_yield_irqs,jobs[0].witness_irqs,jobs[1].witness_irqs,handoffs,reports[0].0,reports[1].0,
    ).ok()
}
