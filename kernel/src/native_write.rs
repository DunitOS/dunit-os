//! Shared bounded write from a complete kernel-owned copy of checked user
//! input. Neither this request nor a numeric identifier confers file access.
//! The caller resolves the real owner (x86 Process FD or private ARM MemFS
//! grant) and supplies its genuine backend write operation.
use crate::{
    fs::vfs::VfsError,
    native_call::numbers::{EFAULT, EINVAL, EIO},
    native_read::{vfs_error_to_errno, MAX_USER_COPY},
};
use alloc::vec::Vec;

pub(crate) struct WriteRequest {
    data: Vec<u8>,
}
impl WriteRequest {
    /// Require exactly the complete bounded input before any backend write.
    /// The caller's actual checked mapping-copy routine owns the page pins,
    /// permission checks, and fallible kernel-buffer allocation. No pinned
    /// user borrow may escape the callback.
    pub(crate) fn from_user(
        address: u64,
        count: usize,
        copy_from_user: impl FnOnce(u64, usize) -> Result<Vec<u8>, i64>,
    ) -> Result<Self, i64> {
        if count > MAX_USER_COPY {
            return Err(EINVAL);
        }
        let data = if count == 0 {
            Vec::new()
        } else {
            copy_from_user(address, count)?
        };
        if data.len() != count {
            return Err(EFAULT);
        }
        Ok(Self { data })
    }

    pub(crate) fn bytes(&self) -> &[u8] {
        &self.data
    }
}

/// Write after caller-owned input copy and authorization. The production x86
/// callback remains OpenFile::write, preserving its backend lock, append
/// cursor and page-cache invalidation. An ARM private grant can supply its
/// actual unmounted MemFS handle operation without enabling mounted writes.
/// Preserve backend short writes and errors, never synthesize consumption.
pub(crate) fn write_owned(
    request: &WriteRequest,
    write: impl FnOnce(&[u8]) -> Result<usize, VfsError>,
) -> i64 {
    if request.data.is_empty() {
        return 0;
    }
    match write(&request.data) {
        Ok(written) if written <= request.data.len() => written as i64,
        Ok(_) => EIO,
        Err(error) => vfs_error_to_errno(error),
    }
}
