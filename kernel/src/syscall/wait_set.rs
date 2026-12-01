//! Call-scoped wait-set. Snapshots survive syscall restart and never retain a
//! userspace pointer to the interest array or a refcount to an open pipe end.
use super::*;
use dunit_wait_abi::*;

pub(crate) struct Pending {
    interests: Vec<(Interest, u64)>,
    output: u64,
    capacity: usize,
    deadline: u64,
}

fn begin(
    input: u64,
    count: usize,
    output: u64,
    capacity: usize,
    timeout: u64,
    flags: u64,
) -> Result<Pending, i64> {
    if flags != 0 || count > MAX_INTERESTS || capacity < count || capacity > MAX_INTERESTS {
        return Err(EINVAL);
    }
    if count != 0 {
        validate_user_mapping(output, count * 24, true)?;
    }
    let bytes = if count == 0 {
        Vec::new()
    } else {
        copy_buffer_from_user(input as *const u8, count * 32)?
    };
    let mut interests = Vec::with_capacity(count);
    for bytes in bytes.chunks_exact(32) {
        let interest = Interest::decode(bytes.try_into().unwrap());
        if !interest.valid() {
            return Err(EINVAL);
        }
        let identity = match interest.kind {
            DESCRIPTOR => {
                crate::process::get_fd(interest.object as u32)
                    .ok_or(EBADF)?
                    .identity
            }
            PROCESS => {
                crate::process::child_exit_snapshot(crate::process::ProcessId(interest.object))
                    .map_err(process_error_to_errno)?;
                0
            }
            _ => 0,
        };
        interests.push((interest, identity));
    }
    let now = crate::clock::monotonic_ns();
    let deadline = if timeout == INFINITE {
        INFINITE
    } else {
        now.saturating_add(timeout).min(INFINITE - 1)
    };
    Ok(Pending {
        interests,
        output,
        capacity,
        deadline,
    })
}

pub(super) fn wait(
    input: u64,
    count: usize,
    output: u64,
    capacity: usize,
    timeout: u64,
    flags: u64,
) -> i64 {
    // Restart retains absolute deadlines and fd identities after a winning wake.
    // Taking the saved state is task-scoped; copying/parsing a new snapshot and
    // allocating output storage need no syscall-wide interrupt exclusion.
    let saved = match crate::process::with_current_thread_mut(|thread| thread.wait_set.take()) {
        Some(value) => value,
        None => return EINVAL,
    };
    let pending = match saved {
        Some(pending) => pending,
        None => match begin(input, count, output, capacity, timeout, flags) {
            Ok(pending) => alloc::boxed::Box::new(pending),
            Err(error) => return error,
        },
    };
    if !pending.interests.is_empty() {
        if let Err(error) =
            validate_user_mapping(pending.output, pending.interests.len() * 24, true)
        {
            return error;
        }
    }
    let mut results = Vec::with_capacity(pending.capacity * 24);
    // A notification between any probe and registration forces an immediate
    // restart. capture_block owns the atomic check/register/state transition;
    // interrupts may run between these independent, owning readiness snapshots.
    let checkpoint = crate::process::wait_checkpoint();
    let now = crate::clock::monotonic_ns();
    let mut wake_deadline = pending.deadline;
    let mut ipc_owner = None;
    let mut indirect = false;
    for (interest, identity) in &pending.interests {
        let mut data = 0;
        let events = match interest.kind {
            IPC => {
                let pid = crate::process::with_current_process(|process| process.pid).unwrap();
                ipc_owner = Some(pid);
                if crate::ipc::get_ipc_manager()
                    .map(|ipc| ipc.has_messages(pid))
                    .unwrap_or(false)
                {
                    READ
                } else {
                    0
                }
            }
            DESCRIPTOR => match crate::process::get_fd(interest.object as u32) {
                Some(entry) if entry.identity == *identity => {
                    indirect |= matches!(entry.target, crate::process::FdTarget::WaitSet { .. });
                    native_fd::readiness_for(&entry, interest.interest as u16) as u32
                }
                _ => HANGUP | ERROR,
            },
            TIMER => {
                wake_deadline = wake_deadline.min(interest.deadline_ns);
                if now >= interest.deadline_ns {
                    ELAPSED
                } else {
                    0
                }
            }
            PROCESS => match crate::process::child_exit_snapshot(crate::process::ProcessId(
                interest.object,
            )) {
                Ok(Some(status)) => {
                    data = ((status.kind as u32 as u64) << 32) | status.code as u32 as u64;
                    EXITED
                }
                Ok(None) => 0,
                // A sibling may reap after registration. Report closure rather
                // than switch to another child or consume a new exit record.
                Err(_) => HANGUP | ERROR,
            },
            _ => unreachable!(),
        };
        if events != 0 {
            results.extend_from_slice(
                &Event {
                    token: interest.token,
                    events,
                    reserved: 0,
                    data,
                }
                .encode(),
            );
        }
    }
    if !results.is_empty() || now >= pending.deadline {
        return match copy_buffer_to_user(pending.output as *mut u8, &results) {
            Ok(()) => (results.len() / 24) as i64,
            Err(error) => error,
        };
    }
    crate::process::with_current_thread_mut(|thread| thread.wait_set = Some(pending)).unwrap();
    match crate::process::wait_set_block_current(wake_deadline, checkpoint, ipc_owner, indirect) {
        Ok(()) => USER_CONTEXT_RETURN_MAGIC,
        Err(error) => {
            // Retire the heap snapshot after the task scope has ended, including
            // failed registration. No allocator/destructor runs under that lock.
            let retired =
                crate::process::with_current_thread_mut(|thread| thread.wait_set.take()).unwrap();
            drop(retired);
            process_error_to_errno(error)
        }
    }
}

pub(super) fn create_persistent(flags: u32) -> i64 {
    if flags & !crate::wait_set::WAITSET_CLOEXEC != 0 {
        return EINVAL;
    }
    let Some(owner) = crate::process::with_current_process(|p| p.pid) else {
        return EINVAL;
    };
    let ws_id = crate::wait_set::create(owner);
    let mut entry = crate::process::FdEntry::new(crate::process::FdTarget::WaitSet { id: ws_id }, 1);
    entry.cloexec = (flags & crate::wait_set::WAITSET_CLOEXEC) != 0;
    match crate::process::allocate_fd(entry) {
        Ok(fd) => fd as i64,
        Err(error) => {
            crate::wait_set::destroy(ws_id);
            process_error_to_errno(error)
        }
    }
}

pub(super) fn ctl_persistent(
    ws_fd: u32,
    op: u32,
    kind: u32,
    object: u64,
    events: u32,
    token: u64,
) -> i64 {
    if !is_valid_fd_number(ws_fd) {
        return EBADF;
    }
    let Some(owner) = crate::process::with_current_process(|p| p.pid) else {
        return EINVAL;
    };
    let ws_id = match crate::process::get_fd(ws_fd).map(|e| e.target) {
        Some(crate::process::FdTarget::WaitSet { id }) => id,
        Some(_) => return EINVAL,
        None => return EBADF,
    };
    crate::wait_set::ctl(owner, ws_id, op, kind, object, events, token)
}

pub(super) fn poll_persistent(
    ws_fd: u32,
    output: u64,
    max_events: usize,
    deadline_ns: u64,
    sigmask_ptr: u64,
    sigsetsize: usize,
) -> i64 {
    if max_events == 0 || max_events > 1024 {
        return EINVAL;
    }
    if sigmask_ptr != 0 && sigsetsize != 8 {
        return EINVAL;
    }
    if !is_valid_fd_number(ws_fd) {
        return EBADF;
    }
    let Some(owner) = crate::process::with_current_process(|p| p.pid) else {
        return EINVAL;
    };
    let ws_id = match crate::process::get_fd(ws_fd).map(|e| e.target) {
        Some(crate::process::FdTarget::WaitSet { id }) => id,
        Some(_) => return EINVAL,
        None => return EBADF,
    };
    if let Err(error) = user_memory::validate_user_pages(output, max_events * 24, true) {
        return error;
    }
    let has_sigmask = sigmask_ptr != 0;
    if has_sigmask {
        let mask_bytes = match copy_buffer_from_user(sigmask_ptr as *const u8, 8) {
            Ok(b) => b,
            Err(e) => return e,
        };
        let temp_mask = u64::from_le_bytes(mask_bytes[0..8].try_into().unwrap());
        let _ = crate::process::with_current_thread_mut(|thread| {
            if thread.signal_state.saved_suspend_mask.is_none() {
                thread.signal_state.saved_suspend_mask = Some(thread.signal_state.mask);
            }
            thread.signal_state.mask = temp_mask & !((1u64 << 8) | (1u64 << 18));
        });
    }

    let restore_mask = || {
        if has_sigmask {
            let _ = crate::process::with_current_thread_mut(|thread| {
                if let Some(saved) = thread.signal_state.saved_suspend_mask.take() {
                    thread.signal_state.mask = saved;
                }
            });
        }
    };

    let checkpoint = crate::process::wait_checkpoint();
    let ready = match crate::wait_set::poll_ready(owner, ws_id, max_events) {
        Ok(list) => list,
        Err(error) => {
            restore_mask();
            return error;
        }
    };
    let now = crate::clock::monotonic_ns();
    if !ready.is_empty() || deadline_ns == 0 || now >= deadline_ns {
        let mut bytes = Vec::with_capacity(ready.len() * 24);
        for ev in &ready {
            bytes.extend_from_slice(&ev.encode());
        }
        let copy_res = copy_buffer_to_user(output as *mut u8, &bytes);
        restore_mask();
        return match copy_res {
            Ok(()) => ready.len() as i64,
            Err(error) => error,
        };
    }

    // Persistent registrations may change while parked and may watch
    // descriptors that reflect another wait-set's IPC readiness.
    match crate::process::wait_set_block_current(deadline_ns, checkpoint, None, true) {
        Ok(()) => USER_CONTEXT_RETURN_MAGIC,
        Err(error) => {
            if error != crate::process::ProcessError::Interrupted {
                restore_mask();
            }
            process_error_to_errno(error)
        }
    }
}
