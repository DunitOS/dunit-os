//! Shared bounded read from an already-authorized VFS open description.
//! A decoded syscall or numeric descriptor alone grants nothing. Production
//! x86 retains its existing process FD lookup; the private ARM fixture holds
//! an actual OpenFile grant. Other FD targets (PTY/pipe/packet/socket/wait)
//! are intentionally not handled here.
use crate::{
    fs::vfs::{OpenFile, VfsError},
    native_call::numbers::*,
};
use alloc::{sync::Arc, vec::Vec};

pub(crate) const MAX_USER_COPY: usize = 64 * 1024;

/// A range-vetted request, not a resident mapping or pointer. The caller must
/// still pass an owner-checked copy sink and a genuinely pinned open file.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ReadRequest {
    address: u64,
    count: usize,
}

impl ReadRequest {
    pub(crate) fn validate(
        address: u64,
        count: usize,
        validate_range: impl FnOnce(u64, usize) -> Result<(), i64>,
    ) -> Result<Self, i64> {
        if count > MAX_USER_COPY {
            return Err(EINVAL);
        }
        if count != 0 {
            validate_range(address, count)?;
        }
        Ok(Self { address, count })
    }
}

/// Read into bounded kernel-owned memory outside mapping/namespace/task
/// locks. Preserve the existing VFS semantics: its cursor advances once read
/// succeeds, even if a subsequent checked user copy faults. Do not rewind a
/// shared description or hold its backend lock over a user-memory operation.
/// EOF/zero count transfers no bytes. Invalid requests never reach this
/// helper; allocation failure is explicit ENOMEM instead of an abort.
pub(crate) fn read_open_file(
    request: ReadRequest,
    pin: impl FnOnce() -> Result<Arc<OpenFile>, VfsError>,
    copy_to_user: impl FnOnce(u64, &[u8]) -> Result<(), i64>,
) -> i64 {
    if request.count == 0 {
        return 0;
    }
    let mut buffer = Vec::new();
    if buffer.try_reserve_exact(request.count).is_err() {
        return ENOMEM;
    }
    buffer.resize(request.count, 0);
    // The authenticated caller supplies the pinned description. The shared
    // service never resolves the raw user descriptor against the VFS table.
    let read = match pin().and_then(|file| file.read(&mut buffer)) {
        Ok(read) if read <= request.count => read,
        Ok(_) => return EIO,
        Err(error) => return vfs_error_to_errno(error),
    };
    if read == 0 {
        return 0;
    }
    match copy_to_user(request.address, &buffer[..read]) {
        Ok(()) => read as i64,
        Err(error) => error,
    }
}

/// Exact native VFS errno conversion shared with all existing x86 services.
pub(crate) fn vfs_error_to_errno(error: VfsError) -> i64 {
    match error {
        VfsError::NotFound => ENOENT,
        VfsError::PermissionDenied => EACCES,
        VfsError::InvalidDescriptor => EBADF,
        VfsError::AlreadyExists => EEXIST,
        VfsError::NotADirectory => ENOTDIR,
        VfsError::IsADirectory => EISDIR,
        VfsError::DirectoryNotEmpty => ENOTEMPTY,
        VfsError::FileTooBig => EFBIG,
        VfsError::InvalidPath => EINVAL,
        VfsError::Unsupported => EOPNOTSUPP,
        VfsError::IoError => EIO,
        VfsError::OutOfMemory => ENOMEM,
        VfsError::NoSpace => ENOSPC,
        VfsError::InvalidInput => EINVAL,
        VfsError::Busy => EBUSY,
        VfsError::WouldBlock => EAGAIN,
        VfsError::BrokenPipe => EPIPE,
    }
}
