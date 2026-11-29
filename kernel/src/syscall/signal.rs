//! Signal syscall handlers (SigAction..SigSuspend).
use super::*;
use crate::process::signal;

const K_SIGACTION_BYTES: usize = 32;
const STACK_T_BYTES: usize = 24;

pub(super) fn sys_sig_action(
    sig: i32,
    act_ptr: *const u8,
    old_ptr: *mut u8,
    sigsetsize: usize,
) -> i64 {
    if sigsetsize != 8 {
        return EINVAL;
    }
    let new_action = if act_ptr.is_null() {
        None
    } else {
        let bytes = match copy_buffer_from_user(act_ptr, K_SIGACTION_BYTES) {
            Ok(bytes) => bytes,
            Err(error) => return error,
        };
        let handler = u64::from_le_bytes(bytes[0..8].try_into().unwrap());
        let flags = u64::from_le_bytes(bytes[8..16].try_into().unwrap());
        let restorer = u64::from_le_bytes(bytes[16..24].try_into().unwrap());
        let mask = u64::from_le_bytes(bytes[24..32].try_into().unwrap());
        if handler > signal::SIG_IGN {
            if restorer == 0 || restorer > USER_SPACE_END || handler > USER_SPACE_END {
                return EINVAL;
            }
        }
        Some(signal::SignalAction {
            handler,
            flags,
            restorer,
            mask,
        })
    };
    if !old_ptr.is_null() {
        if let Err(error) = validate_user_mapping(old_ptr as u64, K_SIGACTION_BYTES, true) {
            return error;
        }
    }
    let old = match signal::sigaction(sig, new_action) {
        Ok(old) => old,
        Err(error) => return process_error_to_errno(error),
    };
    if !old_ptr.is_null() {
        let mut out = [0u8; K_SIGACTION_BYTES];
        out[0..8].copy_from_slice(&old.handler.to_le_bytes());
        out[8..16].copy_from_slice(&old.flags.to_le_bytes());
        out[16..24].copy_from_slice(&old.restorer.to_le_bytes());
        out[24..32].copy_from_slice(&old.mask.to_le_bytes());
        if let Err(error) = copy_buffer_to_user(old_ptr, &out) {
            return error;
        }
    }
    0
}

pub(super) fn sys_sig_procmask(
    how: i32,
    set_ptr: *const u8,
    old_ptr: *mut u8,
    sigsetsize: usize,
) -> i64 {
    if sigsetsize != 8 {
        return EINVAL;
    }
    let new_mask = if set_ptr.is_null() {
        None
    } else {
        if !matches!(
            how,
            signal::SIG_BLOCK | signal::SIG_UNBLOCK | signal::SIG_SETMASK
        ) {
            return EINVAL;
        }
        let bytes = match copy_buffer_from_user(set_ptr, 8) {
            Ok(bytes) => bytes,
            Err(error) => return error,
        };
        Some(u64::from_le_bytes(bytes[0..8].try_into().unwrap()))
    };
    if !old_ptr.is_null() {
        if let Err(error) = validate_user_mapping(old_ptr as u64, 8, true) {
            return error;
        }
    }
    let old = match signal::sigprocmask(how, new_mask) {
        Ok(old) => old,
        Err(error) => return process_error_to_errno(error),
    };
    if !old_ptr.is_null() {
        if let Err(error) = copy_buffer_to_user(old_ptr, &old.to_le_bytes()) {
            return error;
        }
    }
    0
}

pub(super) fn sys_sig_return() -> i64 {
    let user_rsp = unsafe { crate::hal::syscall_get_user_rsp() };
    match signal::sigreturn(user_rsp) {
        Ok(()) => USER_CONTEXT_RETURN_MAGIC,
        Err(error) => process_error_to_errno(error),
    }
}

pub(super) fn sys_sig_kill(pid: i64, sig: i32) -> i64 {
    let Some(caller_pid) = crate::process::with_current_process(|p| p.pid) else {
        return EINVAL;
    };
    if !(0..=signal::MAX_SIGNAL as i32).contains(&sig) {
        return EINVAL;
    }
    let target = if pid == 0 {
        caller_pid
    } else if pid > 0 {
        crate::process::ProcessId(pid as u64)
    } else {
        return EOPNOTSUPP;
    };
    if !crate::process::process_exists(target) {
        return ESRCH;
    }
    if target != caller_pid && !crate::process::current_may_kill(target) {
        return EPERM;
    }
    match signal::send_signal_to_process(target, sig, caller_pid.0 as i32) {
        Ok(()) => 0,
        Err(crate::process::ProcessError::NoSuchProcess) => ESRCH,
        Err(error) => process_error_to_errno(error),
    }
}

pub(super) fn sys_sig_thread_kill(tid: u64, sig: i32) -> i64 {
    if tid == 0 || !(0..=signal::MAX_SIGNAL as i32).contains(&sig) {
        return EINVAL;
    }
    let Some(caller_owner) = crate::process::with_current_process(|p| p.pid) else {
        return EINVAL;
    };
    let target_tid = crate::process::ProcessId(tid);
    match crate::process::thread_owner_of(target_tid) {
        Some(target_owner) => {
            if target_owner != caller_owner && !crate::process::current_may_kill(target_owner) {
                return EPERM;
            }
        }
        None => return ESRCH,
    }
    match signal::send_signal_to_thread(target_tid, sig, caller_owner.0 as i32) {
        Ok(()) => 0,
        Err(crate::process::ProcessError::NoSuchProcess) => ESRCH,
        Err(error) => process_error_to_errno(error),
    }
}

pub(super) fn sys_sig_altstack(ss_ptr: *const u8, old_ptr: *mut u8) -> i64 {
    let new_stack = if ss_ptr.is_null() {
        None
    } else {
        let bytes = match copy_buffer_from_user(ss_ptr, STACK_T_BYTES) {
            Ok(bytes) => bytes,
            Err(error) => return error,
        };
        let sp = u64::from_le_bytes(bytes[0..8].try_into().unwrap());
        let flags = i32::from_le_bytes(bytes[8..12].try_into().unwrap());
        let size = u64::from_le_bytes(bytes[16..24].try_into().unwrap());
        if flags & signal::SS_DISABLE == 0 {
            if size < signal::MINSIGSTKSZ {
                return ENOMEM;
            }
            if sp == 0 || sp.saturating_add(size) > USER_SPACE_END {
                return EFAULT;
            }
            if size > 16 * 1024 * 1024 {
                return ENOMEM;
            }
            if let Err(error) = user_memory::validate_user_pages(sp, size as usize, true) {
                return error;
            }
        }
        Some((sp, flags, size))
    };
    if !old_ptr.is_null() {
        if let Err(error) = validate_user_mapping(old_ptr as u64, STACK_T_BYTES, true) {
            return error;
        }
    }
    let current_rsp = unsafe { crate::hal::syscall_get_user_rsp() };
    let old = match signal::sigaltstack(new_stack, current_rsp) {
        Ok(old) => old,
        Err(error) => return process_error_to_errno(error),
    };
    if !old_ptr.is_null() {
        let mut out = [0u8; STACK_T_BYTES];
        out[0..8].copy_from_slice(&old.0.to_le_bytes());
        out[8..12].copy_from_slice(&old.1.to_le_bytes());
        out[16..24].copy_from_slice(&old.2.to_le_bytes());
        if let Err(error) = copy_buffer_to_user(old_ptr, &out) {
            return error;
        }
    }
    0
}

pub(super) fn sys_sig_pending(set_ptr: *mut u8, sigsetsize: usize) -> i64 {
    if sigsetsize != 8 {
        return EINVAL;
    }
    let pending = match signal::sigpending() {
        Ok(mask) => mask,
        Err(error) => return process_error_to_errno(error),
    };
    if let Err(error) = copy_buffer_to_user(set_ptr, &pending.to_le_bytes()) {
        return error;
    }
    0
}

pub(super) fn sys_sig_suspend(mask_ptr: *const u8, sigsetsize: usize) -> i64 {
    if sigsetsize != 8 {
        return EINVAL;
    }
    let bytes = match copy_buffer_from_user(mask_ptr, 8) {
        Ok(bytes) => bytes,
        Err(error) => return error,
    };
    let temp_mask = u64::from_le_bytes(bytes[0..8].try_into().unwrap());
    let checkpoint = crate::process::wait_checkpoint();
    let ready_now = crate::process::with_current_thread_mut(|thread| {
        if thread.signal_state.saved_suspend_mask.is_none() {
            thread.signal_state.saved_suspend_mask = Some(thread.signal_state.mask);
        }
        thread.signal_state.mask = temp_mask & !((1u64 << 8) | (1u64 << 18));
        signal::has_deliverable_locked(thread)
    });
    match ready_now {
        Some(true) => return EINTR,
        None => return EINVAL,
        Some(false) => {}
    }
    match crate::process::sigsuspend_block_current(checkpoint) {
        Ok(()) => USER_CONTEXT_RETURN_MAGIC,
        Err(crate::process::ProcessError::Interrupted) => EINTR,
        Err(error) => process_error_to_errno(error),
    }
}
