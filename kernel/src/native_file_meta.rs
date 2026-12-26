//! Native seek and stat on genuinely authorized descriptions. No namespace or
//! process lookup occurs here: the syscall caller must establish authority.
//! Both 64-bit Dunit ABIs have the same FileStat representation. Encode its
//! fields explicitly, including padding, rather than copying Rust padding.
use crate::{
    fs::vfs::{FileStat, FileType, OpenFile, VfsError},
    native_read::vfs_error_to_errno,
};
use alloc::sync::Arc;

pub(crate) const FILE_STAT_BYTES: usize = 16;

pub(crate) fn user_file_type(kind: FileType) -> u32 {
    match kind {
        FileType::File => 1,
        FileType::Directory => 2,
        FileType::Device => 3,
    }
}

pub(crate) fn file_stat_bytes(stat: FileStat) -> [u8; FILE_STAT_BYTES] {
    let mut bytes = [0; FILE_STAT_BYTES];
    bytes[..4].copy_from_slice(&user_file_type(stat.file_type).to_le_bytes());
    bytes[8..].copy_from_slice(&(stat.size as u64).to_le_bytes());
    bytes
}

/// Validate the native wire's complete numeric span before resolving the
/// caller's object. The sink still performs the real address-space check.
#[derive(Clone, Copy)]
pub(crate) struct StatRequest(u64);

impl StatRequest {
    pub(crate) fn validate(
        address: u64,
        validate_range: impl FnOnce(u64, usize) -> Result<(), i64>,
    ) -> Result<Self, i64> {
        validate_range(address, FILE_STAT_BYTES)?;
        Ok(Self(address))
    }

    /// The caller can supply either an authorized open description or an
    /// already-normalized path/owned capability. No user pointer or numeric
    /// object identifier is dereferenced here. Do not retain a VFS lock
    /// across the checked output copy.
    pub(crate) fn report(
        self,
        get_stat: impl FnOnce() -> Result<FileStat, VfsError>,
        copy_to_user: impl FnOnce(u64, &[u8]) -> Result<(), i64>,
    ) -> i64 {
        let stat = match get_stat() {
            Ok(stat) => stat,
            Err(error) => return vfs_error_to_errno(error),
        };
        match copy_to_user(self.0, &file_stat_bytes(stat)) {
            Ok(()) => 0,
            Err(error) => error,
        }
    }
}

/// Preserve actual backend signed offset/whence checking and the shared
/// description's cursor. A raw descriptor never establishes authority.
pub(crate) fn seek_open_file(
    offset: i64,
    whence: u32,
    pin: impl FnOnce() -> Result<Arc<OpenFile>, VfsError>,
) -> i64 {
    match pin().and_then(|file| file.seek(offset, whence)) {
        Ok(pos) => pos as i64,
        Err(error) => vfs_error_to_errno(error),
    }
}
