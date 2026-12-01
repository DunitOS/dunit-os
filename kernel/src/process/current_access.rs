//! Non-escaping task scopes. No current selector returns a Process reference.
use super::{
    current_entity_id, current_pid, registry, wake_poll_waiters, Handle, HandleError, Process,
    ProcessError, ProcessId,
};
// HRTB binds all Process/field borrows to the callback. Lookup pins the task
// first and then locks and revalidates it, with no outer IRQ guard.
pub(super) fn with_process<R>(
    pid: ProcessId,
    read: impl for<'a> FnOnce(&'a Process) -> R,
) -> Result<R, ProcessError> {
    let task = registry::task(pid)?;
    let process = task.lock();
    registry::validate(pid, &task)?;
    Ok(read(&process))
}

/// Shared by current owner, current thread and explicit-PID mutation paths.
/// Release retired resources and notify after the task lock restores the
/// caller's interrupt state, including on callback errors.
pub fn with_process_mut<R>(
    pid: ProcessId,
    write: impl for<'a> FnOnce(&'a mut Process) -> Result<R, ProcessError>,
) -> Result<R, ProcessError> {
    let task = registry::task(pid)?;
    let (result, wake, retired) = {
        let mut process = task.lock();
        registry::validate(pid, &task)?;
        let result = write(&mut process);
        (result, process.take_fd_wakeup(), process.take_retired_resources())
    };
    drop(task);
    drop(retired);
    if wake {
        wake_poll_waiters();
    }
    result
}

#[inline]
pub fn with_current_process<R>(read: impl for<'a> FnOnce(&'a Process) -> R) -> Option<R> {
    // Ordinary IRQs do not replace the current context while it runs in CPL0.
    with_process(current_pid()?, read).ok()
}

#[inline]
pub fn with_current_process_mut<R>(write: impl for<'a> FnOnce(&'a mut Process) -> R) -> Option<R> {
    with_process_mut(current_pid()?, |process| Ok(write(process))).ok()
}

#[inline]
pub(crate) fn with_current_thread<R>(read: impl for<'a> FnOnce(&'a Process) -> R) -> Option<R> {
    with_process(current_entity_id()?, read).ok()
}

#[inline]
pub fn with_current_thread_mut<R>(write: impl for<'a> FnOnce(&'a mut Process) -> R) -> Option<R> {
    with_process_mut(current_entity_id()?, |thread| Ok(write(thread))).ok()
}

/// Copy authorization before mutating the target: self-delivery and cross-task
/// delivery use exactly the same path without nested Process borrows/locks.
pub(crate) fn signal_current_handle(handle: Handle, value: u64) -> Option<Result<(), HandleError>> {
    let target = match with_current_process(|process| process.signal_target(handle))? {
        Ok(target) => target,
        Err(error) => return Some(Err(error)),
    };
    Some(
        with_process_mut(target, |process| {
            process.add_pending_signal(value);
            Ok(())
        })
        .map_err(|_| HandleError::NoSuchTarget),
    )
}
