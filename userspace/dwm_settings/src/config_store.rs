//! Preserve the existing editable live document; activate the existing user
//! profile path on first save when the packaged System cannot be opened for
//! writing. Only the initial publication uses no-replace rename: DunitFS does
//! not offer atomic replacement of an existing node.
use crate::{CONFIG_PATH, USER_CONFIG_PATH, SESSION_PATH, USER_SESSION_PATH};
use alloc::format;
use libdunit::{EACCES, EEXIST, EIO, ENOENT, ENOSPC, ENOTDIR, EPERM, FILE_TYPE_DIRECTORY,
    FILE_TYPE_FILE, OPEN_CREATE, OPEN_TRUNC, OPEN_WRITE};

const PERSIST_DIR: &str = "/persist";
const CONFIG_DIR: &str = "/persist/config";
const OPEN_EXCL: usize = 1 << 5; // Existing native exclusive-create flag.
const STAGES: usize = 8;
const CHUNK: usize = 4096;

// Keep the policy independently testable from the native syscall boundary.
trait Store {
    fn read_user(&mut self) -> Result<(), isize>;
    fn kind(&mut self, path: &str) -> Result<Option<u32>, isize>;
    fn mkdir(&mut self, path: &str) -> Result<(), isize>;
    fn open(&mut self, path: &str, flags: usize) -> Result<usize, isize>;
    fn write_existing(&mut self, path: &str, text: &str) -> Result<(), isize>;
    fn write(&mut self, fd: usize, bytes: &[u8]) -> Result<usize, isize>;
    fn sync(&mut self, fd: usize) -> Result<(), isize>;
    fn close(&mut self, fd: usize) -> Result<(), isize>;
    fn rename_new(&mut self, from: &str, to: &str) -> Result<(), isize>;
    fn remove(&mut self, path: &str);
    fn pid(&self) -> u32;
}
struct Native;
fn count(result: isize) -> Result<usize, isize> {
    if result < 0 { Err(result) } else { Ok(result as usize) }
}
fn zero(result: isize) -> Result<(), isize> {
    if result == 0 { Ok(()) } else if result < 0 { Err(result) } else { Err(EIO) }
}
impl Store for Native {
    fn read_user(&mut self) -> Result<(), isize> {
        crate::read_file_checked(USER_CONFIG_PATH).map(|_| ())
    }
    fn kind(&mut self, path: &str) -> Result<Option<u32>, isize> {
        let mut stat = libdunit::FileStat::default();
        match libdunit::stat(path, &mut stat) {
            ENOENT => Ok(None),
            value => { zero(value)?; Ok(Some(stat.file_type)) }
        }
    }
    fn mkdir(&mut self, path: &str) -> Result<(), isize> { zero(libdunit::mkdir(path)) }
    fn open(&mut self, path: &str, flags: usize) -> Result<usize, isize> { count(libdunit::open(path, flags)) }
    fn write_existing(&mut self, path: &str, text: &str) -> Result<(), isize> { libdunit::write_string(path, text) }
    fn write(&mut self, fd: usize, bytes: &[u8]) -> Result<usize, isize> { count(libdunit::write(fd, bytes)) }
    fn sync(&mut self, fd: usize) -> Result<(), isize> { zero(libdunit::fsync(fd)) }
    fn close(&mut self, fd: usize) -> Result<(), isize> { zero(libdunit::close(fd)) }
    fn rename_new(&mut self, from: &str, to: &str) -> Result<(), isize> { zero(libdunit::rename(from, to)) }
    fn remove(&mut self, path: &str) { let _ = libdunit::unlink(path); }
    fn pid(&self) -> u32 { libdunit::get_pid() }
}

fn ensure_directory(io: &mut impl Store) -> Result<(), isize> {
    if io.kind(CONFIG_DIR)?.is_none() {
        match io.mkdir(CONFIG_DIR) {
            Ok(()) | Err(EEXIST) => {},
            Err(error) => return Err(error),
        }
    }
    if io.kind(CONFIG_DIR)? == Some(FILE_TYPE_DIRECTORY) { Ok(()) } else { Err(ENOTDIR) }
}

// A successful write means every byte was accepted, synced and the native
// descriptor was closed. Always close, including after errors.
fn write_synced(io: &mut impl Store, fd: usize, text: &str) -> Result<(), isize> {
    let written = (|| {
        let mut rest = text.as_bytes();
        while !rest.is_empty() {
            let size = rest.len().min(CHUNK);
            let count = io.write(fd, &rest[..size])?;
            if count == 0 || count > size { return Err(EIO); }
            rest = &rest[count..];
        }
        io.sync(fd)
    })();
    let closed = io.close(fd);
    written.and(closed)
}

// Never publish a partial profile/session that would shadow the packaged file
// on the next boot. Each stage is exclusively created; a collision is not ours
// to adopt, truncate, or remove. A concurrently created final file wins.
fn publish_new(io: &mut impl Store, destination: &str, text: &str) -> Result<(), isize> {
    for index in 0..STAGES {
        let stage = format!("{destination}.pending.{}.{index}", io.pid());
        let fd = match io.open(&stage, OPEN_CREATE | OPEN_WRITE | OPEN_EXCL) {
            Ok(fd) => fd,
            Err(EEXIST) => continue,
            Err(error) => return Err(error),
        };
        let result = write_synced(io, fd, text).and_then(|_| io.rename_new(&stage, destination));
        if result.is_err() { io.remove(&stage); }
        return result;
    }
    Err(ENOSPC)
}

fn save_active_with(io: &mut impl Store, text: &str) -> Result<(), isize> {
    match io.read_user() {
        Ok(()) => return io.write_existing(USER_CONFIG_PATH, text),
        Err(ENOENT) => {},
        Err(error) => return Err(error),
    }
    // Do not truncate merely to test write admission. A writable live system
    // retains its established path. Fallback only for an absent or denied
    // System path, not transient I/O errors or a corrupt user profile.
    match io.open(CONFIG_PATH, OPEN_WRITE) {
        Ok(fd) => { io.close(fd)?; io.write_existing(CONFIG_PATH, text) }
        Err(ENOENT | EACCES | EPERM) => { ensure_directory(io)?; publish_new(io, USER_CONFIG_PATH, text) }
        Err(error) => Err(error),
    }
}

fn save_user_with(io: &mut impl Store, text: &str) -> Result<(), isize> {
    ensure_directory(io)?;
    match io.kind(USER_CONFIG_PATH)? {
        Some(FILE_TYPE_FILE) => io.write_existing(USER_CONFIG_PATH, text),
        None => publish_new(io, USER_CONFIG_PATH, text),
        Some(_) => Err(EACCES),
    }
}

// Geometry is independent of the editable desktop profile. Once /persist is
// available, a writable System is not a reason to bypass that directory. If
// /persist is absent (older/minimal live environments), preserve the legacy
// store. Do not silently downgrade an I/O/permission error to volatile storage.
fn save_session_with(io: &mut impl Store, text: &str) -> Result<(), isize> {
    match io.kind(PERSIST_DIR)? {
        None => return io.write_existing(SESSION_PATH, text),
        Some(FILE_TYPE_DIRECTORY) => ensure_directory(io)?,
        Some(_) => return Err(ENOTDIR),
    }
    match io.kind(USER_SESSION_PATH)? {
        Some(FILE_TYPE_FILE) => {
            // DunitFS currently has no atomic replacement for existing nodes.
            let fd = io.open(USER_SESSION_PATH, OPEN_WRITE | OPEN_TRUNC)?;
            write_synced(io, fd, text)
        }
        None => publish_new(io, USER_SESSION_PATH, text),
        Some(_) => Err(EACCES),
    }
}

pub(super) fn save_active(text: &str) -> Result<(), isize> { save_active_with(&mut Native, text) }
pub(super) fn save_user(text: &str) -> Result<(), isize> { save_user_with(&mut Native, text) }
pub(super) fn save_session(text: &str) -> Result<(), isize> { save_session_with(&mut Native, text) }

#[cfg(test)]
#[path = "config_store_tests.rs"]
mod tests;
