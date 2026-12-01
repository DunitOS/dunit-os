//! User execution loop and HAL return requests.
use super::*;

pub fn exit_current_process(code: i32) -> Option<ProcessId> {
    with_current_process_mut(|process| {
        process.exit(code);
        process.pid
    })
}

pub fn request_current_user_exit(code: i32) -> Option<ProcessId> {
    let pid = with_current_process(|process| (!process.is_kernel).then_some(process.pid)).flatten()?;
    crate::cpu::runtime().exit_code.store(code, Ordering::SeqCst);
    crate::cpu::runtime().exit_kind.store(0, Ordering::SeqCst);
    crate::cpu::runtime().exit_requested.store(true, Ordering::SeqCst);
    Some(pid)
}

pub fn request_current_user_fault(fault: ProcessFault) -> Option<ProcessId> {
    let pid = with_current_process(|process| (!process.is_kernel).then_some(process.pid)).flatten()?;
    crate::cpu::runtime().exit_code.store(fault.exit_code(), Ordering::SeqCst);
    crate::cpu::runtime().exit_kind.store(fault_kind_to_i32(fault), Ordering::SeqCst);
    crate::cpu::runtime().exit_requested.store(true, Ordering::SeqCst);
    Some(pid)
}

pub fn user_fault_escape_requested() -> bool {
    crate::cpu::runtime().exit_requested.load(Ordering::SeqCst) && crate::cpu::runtime().exit_kind.load(Ordering::SeqCst) != 0
}

pub fn preempt_switch_requested() -> bool {
    crate::cpu::runtime().preempt_switch_requested.load(Ordering::SeqCst)
}

pub fn clear_preempt_switch() {
    crate::cpu::runtime().preempt_switch_requested.store(false, Ordering::SeqCst);
}

/// Runtime switch for diagnostics; normal operation is preemptive.
pub fn set_preemption_enabled(enabled: bool) {
    PREEMPTION_ENABLED.store(enabled, Ordering::SeqCst);
}

pub fn preemption_enabled() -> bool {
    PREEMPTION_ENABLED.load(Ordering::SeqCst)
}

/// Number of timer-driven context switches committed so far.
pub fn preemption_count() -> u64 {
    PREEMPTION_COUNT.load(Ordering::SeqCst)
}

/// Reset the preemption counter (used to bracket a smoke-test window).
pub fn reset_preemption_count() {
    PREEMPTION_COUNT.store(0, Ordering::SeqCst);
}

pub(super) fn take_process_exit_request() -> Option<(i32, ProcessExitStatus)> {
    if crate::cpu::runtime().exit_requested.swap(false, Ordering::SeqCst) {
        let code = crate::cpu::runtime().exit_code.load(Ordering::SeqCst);
        let kind = crate::cpu::runtime().exit_kind.swap(0, Ordering::SeqCst);
        let status = match kind {
            0 => ProcessExitStatus::Exited(code),
            value => ProcessExitStatus::Fault(fault_kind_from_i32(value, code)),
        };
        Some((code, status))
    } else {
        None
    }
}

pub(super) fn take_process_yield_request() -> bool {
    crate::cpu::runtime().yield_requested.swap(false, Ordering::SeqCst)
}

pub(super) fn take_schedule_hint() -> Option<ProcessId> {
    let pid = crate::cpu::runtime().schedule_hint.swap(0, Ordering::SeqCst);
    if pid == 0 {
        None
    } else {
        Some(ProcessId(pid))
    }
}

fn finalize_dispatched_task(
    next_pid: ProcessId,
    exit: ProcessExit,
    from_hal_return: bool,
    scope: &mut dispatch::DispatchScope,
    frame: dispatch::DispatchFrame,
) -> Result<(), ProcessError> {
    let owner = owner_of(next_pid).ok_or(ProcessError::NoSuchProcess)?;
    if owner == next_pid {
        finalization::begin_group_exit(exit, from_hal_return)?;
        execution::cancel_group_and_notify(owner, exit.status.exit_code());
        scope.restore_root();
        drop(frame);
        finalization::release_group_dispatch(owner);
    } else {
        finalization::begin_dispatched(exit, from_hal_return)?;
        release_finished_thread(next_pid, from_hal_return)?;
        scope.restore_root();
        drop(frame);
        finalization::publish(exit)?;
    }
    finish_group_exit(owner)
}

fn finish_group_exit(owner: ProcessId) -> Result<(), ProcessError> {
    if !finalization::claim_group_cleanup(owner) {
        return Ok(());
    }
    let (status, fds) = with_process_mut(owner, |finished| {
        let status = finished.status.expect("group exit status staged before cleanup");
        Ok((status, finished.take_fd_resources()))
    })?;
    let closed = fds.release();
    if closed > 0 {
        crate::memory::serial_write("[PROCESS-RUN] cleaned fds=");
        serial_write_usize(closed);
        crate::memory::serial_write("\r\n");
    }
    // Pending fd packets can own VFS descriptions or pipe ends independently
    // of the group's descriptor table. Retire them before reporting exit.
    crate::ipc::clear_messages_for_process(owner);
    cleanup_owned_threads(owner)?;
    let resources = with_process_mut(owner, |finished| Ok(finished.take_vm_resources()))?;
    drop(resources);
    let reaped_children = cleanup_prepared_children(owner);
    if reaped_children > 0 {
        crate::memory::serial_write("[PROCESS-RUN] reaped prepared children=");
        serial_write_usize(reaped_children);
        crate::memory::serial_write("\r\n");
    }
    finalization::publish(ProcessExit { pid: owner, status })
}

fn release_yielded_dispatch(
    pid: ProcessId,
    scope: &mut dispatch::DispatchScope,
    frame: dispatch::DispatchFrame,
) -> Result<(), ProcessError> {
    let owner = owner_of(pid);
    // A concurrent finalizer can claim this group as soon as the returned
    // lease drops, including on a park.
    scope.restore_root();
    drop(frame);
    if let Some(owner) = owner {
        finish_group_exit(owner)?;
    }
    Ok(())
}

fn current_group_cancel_code(pid: ProcessId) -> Option<i32> {
    let _irq = InterruptGuard::new();
    let table = registry::table();
    execution::group_cancel_code(&table, pid)
}

#[cfg(feature = "boot-smoke-tests")]
pub(super) fn run_ap_probe(pid: ProcessId) -> Result<(), ProcessError> {
    let mut scope = dispatch::DispatchScope::new()?;
    let mut frame = dispatch::prepare(pid)?;
    crate::cpu::runtime().current_pid.store(pid.0, Ordering::Release);
    unsafe { frame.run(&mut scope)? };
    if take_process_yield_request() {
        return release_yielded_dispatch(pid, &mut scope, frame);
    }
    let (_, status) = take_process_exit_request().ok_or(ProcessError::NotRunnable)?;
    finalize_dispatched_task(pid, ProcessExit { pid, status }, true, &mut scope, frame)
}

pub fn enter_user_process(pid: ProcessId) -> Result<ProcessExit, ProcessError> {
    let mut scope = dispatch::DispatchScope::new()?;
    let root_pid = pid;
    let mut next_pid = pid;
    loop {
        crate::interrupts::service_deferred();
        if let Some(exit) = finalization::published_exit(root_pid) {
            return Ok(exit);
        }
        if is_pid_blocked(next_pid) || finalization::pending_exit(next_pid) {
            let Some(candidate) = scheduler::pick_next_candidate() else {
                return finalization::published_exit(root_pid).ok_or(ProcessError::SchedulerUnavailable);
            };
            next_pid = candidate;
        }
        let mut frame = match dispatch::prepare(next_pid) {
            Ok(frame) => frame,
            Err(error) => {
                if finalization::pending_exit(next_pid) {
                    return Err(ProcessError::SchedulerUnavailable);
                }
                if let Some(exit) = finalization::published_exit(root_pid) {
                    return Ok(exit);
                }
                return Err(error);
            }
        };
        crate::cpu::runtime().current_pid.store(next_pid.0, Ordering::SeqCst);

        if let Some(cancel_code) = current_group_cancel_code(next_pid) {
            let exit = ProcessExit {
                pid: next_pid,
                status: ProcessExitStatus::Exited(cancel_code),
            };
            finalize_dispatched_task(next_pid, exit, false, &mut scope, frame)?;
        } else {
            match unsafe { frame.run(&mut scope) } {
                Ok(()) => {
                    #[cfg(feature = "boot-smoke-tests")]
                    fault_irq_smoke::verify();

                    if take_process_yield_request() {
                        release_yielded_dispatch(next_pid, &mut scope, frame)?;
                    } else {
                        let status = match take_process_exit_request() {
                            Some((_, status)) => status,
                            None => with_process_mut(next_pid, |finished| {
                                Ok(finished
                                    .status
                                    .unwrap_or(ProcessExitStatus::Fault(ProcessFault::Unknown)))
                            })?,
                        };
                        let exit = ProcessExit { pid: next_pid, status };
                        finalize_dispatched_task(next_pid, exit, true, &mut scope, frame)?;
                    }
                }
                Err(ProcessError::NotRunnable | ProcessError::ProcessNotPrepared) => {
                    if let Some(cancel_code) = current_group_cancel_code(next_pid) {
                        let exit = ProcessExit {
                            pid: next_pid,
                            status: ProcessExitStatus::Exited(cancel_code),
                        };
                        finalize_dispatched_task(next_pid, exit, false, &mut scope, frame)?;
                    } else {
                        drop(frame);
                        if next_pid == root_pid {
                            if finalization::pending_exit(root_pid) {
                                return Err(ProcessError::SchedulerUnavailable);
                            }
                            let status = with_process_mut(next_pid, |finished| Ok(finished.status))
                                .ok()
                                .flatten()
                                .unwrap_or(ProcessExitStatus::Exited(-9));
                            return Ok(ProcessExit { pid: next_pid, status });
                        }
                    }
                }
                Err(error) => return Err(error),
            }
        }

        if let Some(exit) = finalization::published_exit(root_pid) {
            return Ok(exit);
        }
        let hinted = take_schedule_hint()
            .filter(|candidate| *candidate != next_pid && is_pid_runnable(*candidate));
        let preferred_root =
            (next_pid != root_pid && is_pid_runnable(root_pid)).then_some(root_pid);
        match hinted
            .or(preferred_root)
            .or_else(|| crate::process::scheduler::pick_next_candidate_excluding(next_pid))
            .or_else(|| is_pid_runnable(next_pid).then_some(next_pid))
        {
            Some(candidate) => {
                next_pid = candidate;
            }
            None => {
                if next_pid == root_pid || is_pid_blocked(root_pid) || finalization::pending_exit(root_pid) {
                    return Err(ProcessError::SchedulerUnavailable);
                }
                next_pid = root_pid;
            }
        }
    }
}



const fn fault_kind_from_i32(value: i32, code: i32) -> ProcessFault {
    match value {
        1 => ProcessFault::PageFault,
        2 => ProcessFault::GeneralProtection,
        3 => ProcessFault::InvalidOpcode,
        4 => ProcessFault::DivideByZero,
        6 => ProcessFault::Signal(-code),
        _ => ProcessFault::Unknown,
    }
}
