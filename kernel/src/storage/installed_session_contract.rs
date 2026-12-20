//! Versioned on-disk boot contract. The kernel knows the initial program,
//! layout marker and mountpoint types, not the userspace service manifest.
use crate::fs::vfs::{FileSystem, FileType, OpenFlags, VfsError};
use alloc::vec::Vec;

pub(super) const INIT_PATH: &str = "/system/bin/init";
pub(super) const MAX_INIT_FILE_BYTES: usize = 8 * 1024 * 1024;
pub(super) const MAX_INIT_MAPPED_BYTES: usize = 32 * 1024 * 1024;
const MARKER_PATH: &str = "/system/share/dunit-layout.v1";
const MARKER: &[u8] = b"DUNIT-LAYOUT-V1\n";

pub(super) fn verified_init_bytes(fs: &mut impl FileSystem) -> Result<Vec<u8>, &'static str> {
    for directory in [
        "/dev", "/devices", "/persist", "/run", "/tmp", "/users", "/var", "/apps",
        "/system", "/system/bin", "/system/lib", "/system/services", "/system/share",
    ] {
        if !fs.stat(directory).is_ok_and(|stat| stat.file_type == FileType::Directory) {
            return Err("system-layout");
        }
    }
    let marker = read_regular_bounded(fs, MARKER_PATH, MARKER.len())
        .map_err(|_| "system-layout")?;
    if marker != MARKER {
        return Err("system-layout");
    }
    read_regular_bounded(fs, INIT_PATH, MAX_INIT_FILE_BYTES)
        .map_err(|error| match error {
            VfsError::NotFound | VfsError::IsADirectory | VfsError::FileTooBig
            | VfsError::InvalidInput => "session-init-file",
            VfsError::OutOfMemory => "session-init-memory",
            _ => "session-init-read",
        })
}

fn read_regular_bounded(fs: &mut impl FileSystem, path: &str, max: usize) -> Result<Vec<u8>, VfsError> {
    let stat = fs.stat(path)?;
    if stat.file_type != FileType::File {
        return Err(VfsError::IsADirectory);
    }
    if stat.size == 0 || stat.size > max {
        return Err(VfsError::FileTooBig);
    }
    let mut buffer = Vec::new();
    buffer.try_reserve_exact(stat.size).map_err(|_| VfsError::OutOfMemory)?;
    buffer.resize(stat.size, 0);
    let handle = fs.open(path, OpenFlags::READ)?;
    let result = (|| {
        let mut done = 0;
        while done < stat.size {
            let count = fs.read(handle, &mut buffer[done..])?;
            if count == 0 || count > stat.size - done {
                return Err(VfsError::IoError);
            }
            done += count;
        }
        let mut extra = [0];
        if fs.read(handle, &mut extra)? != 0 {
            return Err(VfsError::IoError);
        }
        Ok(buffer)
    })();
    let closed = fs.close(handle);
    result.and_then(|data| closed.map(|()| data))
}
