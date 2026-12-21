//! Producer checkpoint, atomic registration and generation-checked wake.
use super::*;

fn capture_block(
    key: WaitKey,
    deadline_ns: Option<u64>,
    restart: bool,
    wait_kind: Option<signal::BlockedWaitKind>,
    checkpoint: Option<WaitCheckpoint>,
    mut call: Option<NativeWaitInvocation>,
) -> Result<(), ProcessError> {
    let entity = current_entity_id().ok_or(ProcessError::NoCurrentProcess)?;
    with_task_record(entity, |process, record| {
        if record.state != ProcessState::Running {
            return Err(ProcessError::NotRunnable);
        }
        if process.is_kernel {
            return Err(ProcessError::InvalidUserContext);
        }
        if signal::has_deliverable_locked(process) {
            if matches!(wait_kind, Some(signal::BlockedWaitKind::PipeIo))
                && signal::deliverable_restarts_pipe_locked(process)
            {
                unsafe {
                    crate::hal::syscall_restart_user_context(&mut process.context);
                }
                process.signal_state.interrupted_wait = wait_kind;
                record.state = ProcessState::Ready;
                process.state = ProcessState::Ready;
                return Ok(());
            }
            return Err(ProcessError::Interrupted);
        }
        if call.is_some() {
            let mut context = CpuContext::new();
            unsafe { crate::hal::syscall_restart_user_context(&mut context); }
            let site = wait_context::restart_site(&context).ok_or(ProcessError::InvalidUserContext)?;
            if !process.wait_set.park(site, &mut call) {
                return Err(ProcessError::Busy);
            }
            // The owned call and its continuation are published together,
            // even if the checkpoint wins and no queue record is needed.
            process.context = context;
        } else {
            unsafe {
                if restart {
                    crate::hal::syscall_restart_user_context(&mut process.context);
                } else {
                    crate::hal::syscall_capture_user_context(&mut process.context, 0);
                }
            }
        }
        let mut queue = WAIT_QUEUE.lock();
        let retry = record.execution.pending_cancel().is_some()
            || checkpoint
                .map(|checkpoint| queue.changed(checkpoint))
                .unwrap_or(false)
            || deadline_ns
                .map(|deadline| crate::clock::monotonic_ns() >= deadline)
                .unwrap_or(false);
        record.state = if retry {
            process.signal_state.interrupted_wait = None;
            ProcessState::Ready
        } else {
            process.signal_state.interrupted_wait = wait_kind;
            ProcessState::Blocked
        };
        process.state = record.state;
        record.wait_generation = if retry {
            None
        } else {
            Some(queue.push(WaitEntry {
                entity,
                key,
                deadline_ns,
            }))
        };
        Ok(())
    })?;
    crate::cpu::runtime()
        .yield_requested
        .store(true, Ordering::SeqCst);
    crate::cpu::runtime()
        .schedule_hint
        .store(0, Ordering::SeqCst);
    Ok(())
}
/// Snapshot before the producer predicate, then compare at registration.
/// A winning notification retries/returns without ever parking.
pub(crate) fn block_current(
    ipc: Option<ProcessId>,
    deadline_ns: Option<u64>,
    checkpoint: Option<WaitCheckpoint>,
) -> Result<(), ProcessError> {
    let kind = if ipc.is_some() {
        signal::BlockedWaitKind::WaitEvent
    } else {
        signal::BlockedWaitKind::Sleep
    };
    capture_block(
        ipc.map(WaitKey::Ipc).unwrap_or(WaitKey::Timer),
        deadline_ns,
        false,
        Some(kind),
        checkpoint,
        None,
    )
}
pub(crate) fn pipe_block_current(id: u64, checkpoint: WaitCheckpoint) -> Result<(), ProcessError> {
    capture_block(
        WaitKey::Pipe(id),
        None,
        true,
        Some(signal::BlockedWaitKind::PipeIo),
        Some(checkpoint),
        None,
    )
}
pub(crate) fn poll_block_current(
    deadline_ns: u64,
    checkpoint: WaitCheckpoint,
) -> Result<(), ProcessError> {
    readiness_block(deadline_ns, WaitKey::Poll, signal::BlockedWaitKind::Poll, checkpoint)
}
pub(crate) fn wait_set_block_current(
    deadline_ns: u64,
    checkpoint: WaitCheckpoint,
    ipc_owner: Option<ProcessId>,
    indirect: bool,
) -> Result<(), ProcessError> {
    readiness_block(
        deadline_ns,
        WaitKey::WaitSet { inbox: ipc_owner, indirect },
        signal::BlockedWaitKind::WaitSet,
        checkpoint,
    )
}
pub(crate) fn call_wait_set_block_current(
    deadline_ns: u64,
    checkpoint: WaitCheckpoint,
    ipc_owner: Option<ProcessId>,
    indirect: bool,
    call: NativeWaitInvocation,
) -> Result<(), ProcessError> {
    let deadline_ns = (deadline_ns != u64::MAX).then_some(deadline_ns);
    // Keep ownership out of the generic interrupted_wait marker. Normal
    // producer wakeups may clear that marker without ending this invocation.
    capture_block(WaitKey::WaitSet { inbox: ipc_owner, indirect }, deadline_ns, true,
        None, Some(checkpoint), Some(call))
}

pub(crate) fn sigsuspend_block_current(checkpoint: WaitCheckpoint) -> Result<(), ProcessError> {
    capture_block(
        WaitKey::Poll,
        None,
        true,
        Some(signal::BlockedWaitKind::SigSuspend),
        Some(checkpoint),
        None,
    )
}
fn readiness_block(
    deadline_ns: u64,
    key: WaitKey,
    wait_kind: signal::BlockedWaitKind,
    checkpoint: WaitCheckpoint,
) -> Result<(), ProcessError> {
    let deadline_ns = (deadline_ns != u64::MAX).then_some(deadline_ns);
    capture_block(key, deadline_ns, true, Some(wait_kind), Some(checkpoint), None)
}
fn wake_entry_inner(entry: WaitEntry, generation: u64, clear_interrupt: bool) {
    let ready = with_task_record(entry.entity, |process, record| {
        if record.state != ProcessState::Blocked || record.wait_generation != Some(generation) {
            return Ok(false);
        }
        #[cfg(feature = "boot-smoke-tests")]
        {
            process.schedule_sample.woke_at = scheduler_profile::stamp();
        }
        process.ready_preference.woken = true;
        record.wait_generation = None;
        record.state = ProcessState::Ready;
        process.state = ProcessState::Ready;
        if clear_interrupt {
            process.signal_state.interrupted_wait = None;
        }
        Ok(true)
    })
    .unwrap_or(false);
    if ready {
        let _ = scheduler::enqueue_ready(entry.entity);
    }
}
pub(super) fn wake_entry(entry: WaitEntry, generation: u64) {
    wake_entry_inner(entry, generation, true);
}
pub(super) fn wake_signal_entry(entry: WaitEntry, generation: u64) {
    wake_entry_inner(entry, generation, false);
}

pub(super) fn cancel_waiters(
    owner: ProcessId,
    pids: &[Option<ProcessId>],
    overflow: bool,
) -> usize {
    if pids.is_empty() && !overflow {
        return 0;
    }
    let mut woken = wait_queue::wake_matching(
        &WAIT_QUEUE,
        |entry| pids.iter().flatten().any(|pid| *pid == entry.entity),
        0,
        wake_entry,
    );
    if !overflow {
        return woken;
    }
    // > 32 group members: collect any remaining blocked cancelled members in
    // batches under RECORDS so unrelated processes are never spuriously woken.
    let mut extra = [None; 32];
    loop {
        let extra_count = {
            let table = process_table();
            let mut n = 0usize;
            for record in table.iter() {
                if (record.pid == owner || record.owner == Some(owner))
                    && record.state == ProcessState::Blocked
                    && record.execution.pending_cancel().is_some()
                {
                    extra[n] = Some(record.pid);
                    n += 1;
                    if n == extra.len() {
                        break;
                    }
                }
            }
            n
        };
        if extra_count == 0 {
            break;
        }
        let step = wait_queue::wake_matching(
            &WAIT_QUEUE,
            |entry| {
                extra[..extra_count]
                    .iter()
                    .flatten()
                    .any(|pid| *pid == entry.entity)
            },
            0,
            wake_entry,
        );
        if step == 0 {
            break;
        }
        woken += step;
    }
    woken
}
