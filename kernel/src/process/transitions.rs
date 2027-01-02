//! Context/lifecycle publication. Task -> registry, then unlocked notifications.
use super::*;

fn make_ready(pid: ProcessId, reason: &str) -> Result<(), ProcessError> {
    let from = with_task_record(pid, |process, record| {
        let ready = record.state.make_ready().ok_or(ProcessError::ProcessNotPrepared)?;
        let from = record.state;
        record.state = ready;
        process.state = ready;
        Ok(from)
    })?;
    if from != ProcessState::Ready {
        log_process_transition(pid, from, ProcessState::Ready, reason);
    }
    if scheduler::enqueue_ready(pid).is_err() {
        crate::memory::serial_write("[SCHED] enqueue rejected pid=");
        serial_write_u64(pid.0);
        crate::memory::serial_write("\r\n");
        return Err(ProcessError::NotRunnable);
    }
    Ok(())
}
/// Both pre-publication ELF contexts were prepared by installed boot. Check
/// relationship/state before making either candidate schedulable. No queue
/// entry is visible until the scheduler's single locked pair publication.
/// On any error the boot-session guard retires both never-admitted records.
pub(crate) fn publish_installed_boot_pair(parent: ProcessId, child: ProcessId) -> Result<(), ProcessError> {
    if parent == child || crate::hal::installed_root_mode() != crate::hal::InstalledRootMode::DwmV1 {
        return Err(ProcessError::InvalidUserContext);
    }
    let kernel=with_current_process(|p| p.is_kernel.then_some(p.pid)).flatten()
        .ok_or(ProcessError::InvalidUserContext)?;
    for (pid, expected_parent) in [(parent, kernel), (child, parent)] {
        with_task_record(pid, |p, record| {
            if p.is_kernel || p.privileged || record.owner.is_some() || !record.waitable
                || record.parent != Some(expected_parent) || record.has_run
                || record.state != ProcessState::Prepared || record.execution.busy()
                || p.address_space.is_none() || p.kernel_stack_top().is_none()
                || !p.context.location().has_entry_and_stack()
            { return Err(ProcessError::ProcessNotPrepared); }
            Ok(())
        })?;
    }
    for pid in [parent, child] {
        with_task_record(pid, |p, record| {
            if record.state != ProcessState::Prepared || record.execution.busy() {
                return Err(ProcessError::ProcessNotPrepared);
            }
            p.state=ProcessState::Ready; record.state=ProcessState::Ready;
            Ok(())
        })?;
        log_process_transition(pid, ProcessState::Prepared, ProcessState::Ready, "installed-pair-prepared");
    }
    scheduler::enqueue_installed_pair(parent, child)
}

pub fn mark_process_prepared_as_ready(pid: ProcessId) -> Result<(), ProcessError> {
    make_ready(pid, "prepare-ready")
}
pub fn mark_process_ready(pid: ProcessId) {
    let _ = make_ready(pid, "elf-ready");
}
pub fn save_current_user_context_for_yield(next: ProcessId) -> Result<ProcessId, ProcessError> {
    let pid = current_entity_id().ok_or(ProcessError::NoCurrentProcess)?;
    with_task_record(pid, |process, record| {
        let ready = record.state.suspend(false).ok_or(ProcessError::NotRunnable)?;
        if process.is_kernel {
            return Err(ProcessError::InvalidUserContext);
        }
        unsafe {
            crate::hal::syscall_capture_user_context(&mut process.context, 0);
        }
        record.state = ready;
        process.state = ready;
        Ok(())
    })?;
    crate::cpu::runtime()
        .yield_requested
        .store(true, Ordering::SeqCst);
    crate::cpu::runtime()
        .schedule_hint
        .store(next.0, Ordering::SeqCst);
    // The dispatch lease publishes queue admission after HAL/FPU return.
    Ok(pid)
}

pub fn timer_preempt_save_and_schedule(frame: &crate::interrupts::InterruptFrame) {
    if !PREEMPTION_ENABLED.load(Ordering::SeqCst) {
        return;
    }
    let Some(current) = current_entity_id() else {
        return;
    };
    if !with_task_record(current, |process, record| {
        Ok(record.state == ProcessState::Running && !process.is_kernel)
    })
    .unwrap_or(false)
    {
        return;
    }
    let Some(next) = scheduler::pick_next_candidate_excluding(current) else {
        return;
    };
    if with_task_record(current, |process, record| {
        let ready = record.state.suspend(false).ok_or(ProcessError::NotRunnable)?;
        if process.is_kernel {
            return Err(ProcessError::NotRunnable);
        }
        process.context = CpuContext::from_interrupt(frame);
        record.state = ready;
        process.state = ready;
        Ok(())
    })
    .is_err()
    {
        return;
    }
    log_process_transition(
        current,
        ProcessState::Running,
        ProcessState::Ready,
        "preempt",
    );
    // The lease requeues after the interrupt frame hands back to HAL.
    PREEMPTION_COUNT.fetch_add(1, Ordering::SeqCst);
    crate::cpu::runtime()
        .yield_requested
        .store(true, Ordering::SeqCst);
    crate::cpu::runtime()
        .schedule_hint
        .store(next.0, Ordering::SeqCst);
    crate::cpu::runtime()
        .preempt_switch_requested
        .store(true, Ordering::SeqCst);
}
