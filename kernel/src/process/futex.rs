//! Futex admission and clear-child-tid; task/mapping before wait queue locking.
use super::user_word::UserWord;
use super::*;

/// Outcome of a futex-style compare-and-block attempt.
pub enum FutexWaitOutcome {
    /// The word matched `expected`; the caller was parked and must return the
    /// user-context-return sentinel (it will resume on wake).
    Parked,
    /// The word did not match `expected`; the caller should report EAGAIN.
    ValueMismatch,
}

/// Record the calling thread's clear-child-tid word (0 clears it).
pub fn set_current_clear_child_tid(addr: u64) {
    with_current_thread_mut(|thread| thread.clear_child_tid = addr);
}

/// Process-owner exit can clear its word before destroying the whole group.
pub fn run_clear_child_tid_on_exit() {
    let addr = match with_current_thread(|thread| thread.clear_child_tid) {
        Some(addr) => addr,
        None => return,
    };
    if addr == 0 {
        return;
    }
    let owner = match current_pid() {
        Some(owner) => owner,
        None => return,
    };
    let cleared = process_address_space(owner)
        .ok()
        .map(|space| UserWord::clear(&space.lock(), addr))
        .unwrap_or(false);
    if cleared {
        futex_wake(addr, 0); // wake all waiters on the word
    }
}

/// A joiner can observe the clear directly, without sleeping in futex. Publish
/// the native join record under the same registry guard as the Release store.
pub(super) fn publish_thread_exit(
    exit: ProcessExit,
    owner: ProcessId,
    addr: u64,
) -> Result<(), ProcessError> {
    let space = process_address_space(owner)?;
    let mut cleared = false;
    let retired = {
        let mapping = space.lock();
        finalization::publish_record(exit, || {
            cleared = UserWord::clear(&mapping, addr);
        })?
    };
    if cleared {
        wake_word(owner, addr, 0);
    }
    finalization::notify_exit(retired);
    Ok(())
}

/// Acquire process state and the mapping before WAIT_QUEUE. Keep comparison
/// and registration under that queue lock; no task lookup or AddressSpace lock
/// acquisition is allowed while it is held. A cancellation or expired
/// deadline visible before registration leaves the captured task runnable.
/// Returns Parked when the caller was blocked,
/// ValueMismatch when the word differs from `expected` (map to EAGAIN), or an
/// error (an unmapped word yields InvalidMemoryRange -> EFAULT at the syscall).
pub fn futex_wait(
    addr: u64,
    expected: u32,
    deadline_ns: Option<u64>,
) -> Result<FutexWaitOutcome, ProcessError> {
    let entity = current_entity_id().ok_or(ProcessError::NoCurrentProcess)?;
    let owner = owner_of(entity).ok_or(ProcessError::NoSuchProcess)?;
    let space = process_address_space(owner)?;
    let task = registry::task(entity)?;
    let mut process = task.lock();
    let address_space = space.lock();
    let mut table = process_table();
    let index = process_record_index(&table, entity).ok_or(ProcessError::NoSuchProcess)?;
    let record = &mut table[index];
    registry::verify(record, &task)?;
    let word = UserWord::new(&address_space, addr).ok_or(ProcessError::InvalidMemoryRange)?;
    if signal::has_deliverable_locked(&process) {
        return Err(ProcessError::Interrupted);
    }
    // Lock order: task -> AddressSpace -> registry -> wait registrations. The mapping
    // guard protects translation/backing through the final compare and enqueue.
    let mut queue = WAIT_QUEUE.lock();
    if word.load() != expected {
        return Ok(FutexWaitOutcome::ValueMismatch);
    }
    let ready = record.state.suspend(false).ok_or(ProcessError::NotRunnable)?;
    let blocked = record.state.suspend(true).expect("running futex owner");
    if process.is_kernel {
        return Err(ProcessError::InvalidUserContext);
    }
    unsafe {
        crate::hal::syscall_capture_user_context(&mut process.context, 0);
    }
    if record.execution.pending_cancel().is_some()
        || deadline_ns.is_some_and(|end| crate::clock::monotonic_ns() >= end)
    {
        process.signal_state.interrupted_wait = None;
        record.state = ready;
        record.wait_generation = None;
    } else {
        process.signal_state.interrupted_wait = Some(signal::BlockedWaitKind::Futex);
        record.state = blocked;
        record.wait_generation = Some(queue.push(WaitEntry {
            entity,
            key: WaitKey::Word { owner, addr },
            deadline_ns,
        }));
    }
    process.state = record.state;
    crate::cpu::runtime()
        .yield_requested
        .store(true, Ordering::SeqCst);
    crate::cpu::runtime()
        .schedule_hint
        .store(0, Ordering::SeqCst);
    Ok(FutexWaitOutcome::Parked)
}

/// Wake up to `max` waiters parked on the futex word at `addr` in the current
/// address space. `max == 0` means wake all waiters. Returns the count woken.
pub fn futex_wake(addr: u64, max: usize) -> usize {
    let Some(owner) = current_pid() else {
        return 0;
    };
    wake_word(owner, addr, max)
}

fn wake_word(owner: ProcessId, addr: u64, max: usize) -> usize {
    let target = WaitKey::Word { owner, addr };
    wake_matching(&WAIT_QUEUE, |entry| entry.key == target, max, wake_entry)
}
