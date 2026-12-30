//! Own-process sealed-copy descriptor: no attachments, transfer or raw IDs.
use super::*;

pub(super) fn operation(op: u64, value: u64, length: u64, flags: u64, reserved1: u64, reserved2: u64) -> i64 {
    if flags != 0 || reserved1 != 0 || reserved2 != 0 { return EINVAL; }
    match op {
        0 => {
            if length == 0 || length > crate::process::SEALED_MAX_BYTES as u64 { return EINVAL; }
            let Some(owner) = crate::process::with_current_process(|p| (!p.is_kernel).then_some(p.pid)).flatten() else { return EINVAL; };
            let bytes = match copy_buffer_from_user(value as *const u8, length as usize) {
                Ok(data) => data,
                Err(error) => return error,
            };
            let buffer = match crate::process::create_sealed_copy(&bytes) {
                Ok(buffer) => buffer,
                Err(error) => return process_error_to_errno(error),
            };
            // The original Arc remains outside the process scope, including on
            // rejected allocation or process retirement.
            crate::process::with_current_process_mut(|p| {
                if p.pid != owner || p.is_kernel || matches!(p.state, crate::process::ProcessState::Dead | crate::process::ProcessState::Reaped) {
                    return Err(crate::process::ProcessError::NoCurrentProcess);
                }
                p.allocate_fd(crate::process::FdEntry::sealed_buffer(buffer.clone()))
            }).ok_or(EINVAL)
                .and_then(|result| result.map_err(process_error_to_errno))
                .map(|fd| fd as i64).unwrap_or_else(|error| error)
        }
        1 => {
            if length != 0 { return EINVAL; }
            let Ok(fd) = u32::try_from(value) else { return EBADF; };
            let Some(entry) = crate::process::get_fd(fd) else { return EBADF; };
            if entry.target != crate::process::FdTarget::SealedBuffer { return EBADF; }
            entry.sealed_buffer.as_deref().map_or(EBADF, |buffer| buffer.len() as i64)
        }
        _ => EOPNOTSUPP,
    }
}
