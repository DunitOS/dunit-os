//! Close execution admission before cleanup; publish exit only after cleanup.
use super::*;

/// `returned` is valid only for the local dispatcher after HAL/FPU/TLS return.
/// External kill may retire unused reservations on an owner process, never an
/// entered CPU or an individual secondary thread.
pub(super) fn begin(exit: ProcessExit, returned: bool) -> Result<(), ProcessError> {
    if returned {
        return begin_inner(exit, true, false, false);
    }
    let from = registry::with_quiescent_group(exit.pid, |process, record| {
        close_admission(process, record, exit, false, false)
    })?;
    announce(exit.pid, from);
    Ok(())
}

/// Dispatcher finalization allows cancelling a dispatched secondary thread
/// cleanly even before it has entered HAL (`returned == false`).
pub(super) fn begin_dispatched(exit: ProcessExit, returned: bool) -> Result<(), ProcessError> {
    begin_inner(exit, returned, true, false)
}

/// Close the owner's admission while existing sibling dispatches return.
pub(super) fn begin_group_exit(exit: ProcessExit, returned: bool) -> Result<(), ProcessError> {
    begin_inner(exit, returned, true, true)
}

fn begin_inner(
    exit: ProcessExit,
    returned: bool,
    allow_thread_cancel: bool,
    defer_group: bool,
) -> Result<(), ProcessError> {
    let from = {
        let task = registry::task(exit.pid)?;
        let _irq = InterruptGuard::new();
        let mut process = task.lock();
        let mut records = process_table();
        let index = process_record_index(&records, exit.pid).ok_or(ProcessError::NoSuchProcess)?;
        registry::verify(&records[index], &task)?;
        if let Some(owner) = records[index].owner {
            let owner_index =
                process_record_index(&records, owner).ok_or(ProcessError::NoSuchProcess)?;
            let owner = &records[owner_index];
            if defer_group || (matches!(owner.state, ProcessState::Dead | ProcessState::Reaped)
                && !owner.execution.group_cleanup_pending())
            {
                return Err(ProcessError::NotRunnable);
            }
        } else if !defer_group && siblings_busy(&records, exit.pid) {
            return Err(ProcessError::NotRunnable);
        }
        let record = &mut records[index];
        let from = close_admission(&mut process, record, exit, returned, allow_thread_cancel)?;
        if defer_group {
            record.execution.defer_group_cleanup();
        }
        from
    };
    announce(exit.pid, from);
    Ok(())
}

fn announce(pid: ProcessId, from: ProcessState) {
    // Dead prevents new dispatch and stale wakes. The execution cleanup fence
    // also excludes wait/reap/replace until publish, even after lease drop.
    scheduler::remove(pid);
    remove_waiter(pid);
    log_process_transition(pid, from, ProcessState::Dead, "finalize");
}

fn siblings_busy(records: &[ProcessRecord], owner: ProcessId) -> bool {
    records.iter().any(|record| record.owner == Some(owner) && record.execution.retirement_blocked())
}

pub(super) fn release_group_dispatch(pid: ProcessId) {
    let mut records = process_table();
    let index = process_record_index(&records, pid).expect("owner remains fenced during group exit");
    records[index].execution.release_group_dispatch();
}

pub(super) fn claim_group_cleanup(pid: ProcessId) -> bool {
    let mut records = process_table();
    let Some(index) = process_record_index(&records, pid) else {
        return false;
    };
    records[index].execution.group_cleanup_pending()
        && !siblings_busy(&records, pid)
        && records[index].execution.claim_group_cleanup()
}

pub(super) fn published_exit(pid: ProcessId) -> Option<ProcessExit> {
    let records = process_table();
    let record = &records[process_record_index(&records, pid)?];
    if record.execution.busy() || record.state != ProcessState::Dead {
        return None;
    }
    record.status.map(|status| ProcessExit { pid, status })
}

pub(super) fn pending_exit(pid: ProcessId) -> bool {
    let records = process_table();
    process_record_index(&records, pid).is_some_and(|index| records[index].execution.finalizing())
}

fn close_admission(
    process: &mut Process,
    record: &mut ProcessRecord,
    exit: ProcessExit,
    returned: bool,
    allow_thread_cancel: bool,
) -> Result<ProcessState, ProcessError> {
    if process.is_kernel {
        return Err(ProcessError::InvalidUserContext);
    }
    if matches!(record.state, ProcessState::Dead | ProcessState::Reaped) {
        return Err(ProcessError::NotRunnable);
    }
    if !returned && !allow_thread_cancel && record.owner.is_some() {
        return Err(ProcessError::NoSuchProcess);
    }
    if !record
        .execution
        .begin_finalization(returned.then(crate::cpu::index))
    {
        return Err(ProcessError::NotRunnable);
    }
    let from = record.state;
    record.state = ProcessState::Dead;
    record.status = None;
    record.has_run = true;
    match exit.status {
        ProcessExitStatus::Exited(code) => process.exit(code),
        ProcessExitStatus::Fault(fault) => process.fault(fault),
    }
    Ok(from)
}

pub(super) fn publish(exit: ProcessExit) -> Result<(), ProcessError> {
    let retired = {
        let mut records = process_table();
        let index = process_record_index(&records, exit.pid).ok_or(ProcessError::NoSuchProcess)?;
        let record = &mut records[index];
        if record.state != ProcessState::Dead || !record.execution.complete_finalization() {
            return Err(ProcessError::NotRunnable);
        }
        record.status = Some(exit.status);
        if record.owner.is_some() && record.thread_auto_reap {
            Some(records.remove(index))
        } else {
            None
        }
    };
    // Detached status storage and any final task owner retire outside metadata.
    drop(retired);
    wake_wait_set_waiters();
    Ok(())
}
