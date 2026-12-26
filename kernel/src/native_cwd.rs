//! Task-owned lexical working directory and the common native GetCwd/Chdir
//! service. A directory string is state, not a file capability. Lookup and
//! user copy must be supplied by the actual owning runtime.
use alloc::{string::String, vec::Vec};
use crate::{
    fs::vfs::{self, FileStat, FileType},
    native_call::numbers::{EFAULT, EINVAL, ENAMETOOLONG, ENOMEM, ENOTDIR},
    native_read::vfs_error_to_errno,
};

pub(crate) const MAX_PATH_BYTES: usize = 256;

/// The exact bounded native pointer+length path contract. Only an owned
/// checked copy can reach parsing; overlong requests precede memory access.
pub(crate) fn copy_user_path(
    len: usize,
    copy: impl FnOnce(usize) -> Result<Vec<u8>, i64>,
) -> Result<String, i64> {
    if len > MAX_PATH_BYTES { return Err(ENAMETOOLONG); }
    let bytes = copy(len)?;
    if bytes.len() != len { return Err(EFAULT); }
    if bytes.contains(&0) { return Err(EINVAL); }
    String::from_utf8(bytes).map_err(|_| EINVAL)
}

/// One independently owned canonical path, cloned on existing x86 process
/// inheritance. There is no namespace-global current directory.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct WorkingDirectory(String);

impl WorkingDirectory {
    pub(crate) fn root() -> Self { Self(String::from("/")) }

    pub(crate) fn as_str(&self) -> &str { &self.0 }

    /// Build a complete candidate and check the actual directory before the
    /// caller commits the new state. The lookup callback can enforce a
    /// narrower already-authorized directory metadata scope.
    pub(crate) fn resolve(
        &self, path: &str,
        lookup: impl FnOnce(&str) -> Result<FileStat, i64>,
    ) -> Result<Self, i64> {
        let mut buffer = [0; MAX_PATH_BYTES];
        let normalized = vfs::normalize_path_into(path, self.as_str(), &mut buffer)
            .map_err(vfs_error_to_errno)?;
        if lookup(normalized)?.file_type != FileType::Directory { return Err(ENOTDIR); }
        let mut owned = String::new();
        owned.try_reserve_exact(normalized.len()).map_err(|_| ENOMEM)?;
        owned.push_str(normalized);
        Ok(Self(owned))
    }

    /// Native return counts path bytes, not the trailing NUL. The existing
    /// length/errno order is retained. Copy the full checked span once; a
    /// bad terminator page must not leave a partially written path.
    pub(crate) fn report(
        &self, len: usize,
        copy: impl FnOnce(&[u8]) -> Result<(), i64>,
    ) -> i64 {
        if len == 0 { return EINVAL; }
        let size = self.0.len();
        if size >= len { return ENAMETOOLONG; }
        let mut bytes = [0; MAX_PATH_BYTES + 1];
        bytes[..size].copy_from_slice(self.0.as_bytes());
        match copy(&bytes[..size + 1]) {
            Ok(()) => size as i64,
            Err(error) => error,
        }
    }
}

impl core::ops::Deref for WorkingDirectory {
    type Target = str;
    fn deref(&self) -> &str { self.as_str() }
}
