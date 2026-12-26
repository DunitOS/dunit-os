//! Same native VFS ownership fixture on ARM and the x86 host gate. It owns
//! real registry references and pins, not a fabricated Process / PID or
//! simulated IPC message. No device or process authority is admitted here.
use super::OwnerRefs;
use crate::fs::vfs::{self, FileDescriptor, OpenFlags, VfsError};

#[derive(Default)]
struct ScopedOwner(OwnerRefs);
impl Drop for ScopedOwner {
    fn drop(&mut self) {
        self.0.release_all();
    }
}

/// A separately retained reference, as held by an in-flight transfer.
/// Accounting tests only: this is not an IPC or userspace grant.
struct SeparateRetain(FileDescriptor);
impl SeparateRetain {
    fn acquire(fd: FileDescriptor) -> Option<Self> {
        vfs::get_vfs()?.retain(fd).ok()?;
        Some(Self(fd))
    }
}
impl Drop for SeparateRetain {
    fn drop(&mut self) {
        let _ = vfs::close_fd(self.0);
    }
}

pub(crate) fn check_owner_lifecycle(cwd: &str, path: &str, expected: &[u8]) -> Option<()> {
    let namespace_count = vfs::get_vfs()?.open_file_count();
    let handles = vfs::root_memfs_stats().open_handles;

    let mut source = ScopedOwner::default();
    let fd = vfs::open_path(cwd, path, OpenFlags::READ).ok()?;
    if !source.0.attach_local(fd) || source.0.attach_local(fd)
        || source.0.local_count(fd) != Some(2) {
        return None;
    }
    let pin = vfs::pin_file(fd).ok()?;
    // A prepared child inherits two local dup slots, but only one global
    // retain. Its read cursor is the same open description, not a reopened file.
    let mut child = ScopedOwner::default();
    child.0.inherit(fd).ok()?;
    child.0.inherit(fd).ok()?;
    if child.0.local_count(fd) != Some(2) { return None; }
    let inherited_pin = vfs::pin_file(fd).ok()?;
    if !alloc::sync::Arc::ptr_eq(&pin, &inherited_pin) { return None; }
    let mut bytes = [0u8; 17];
    let length = bytes.len().min(expected.len());
    if inherited_pin.read(&mut bytes[..length]).ok()? != length
        || bytes[..length] != expected[..length]
        || pin.seek(0, 1).ok()? != length as u64 {
        return None;
    }
    drop(inherited_pin);

    // Partial inheritance must undo its one global retain even though it has
    // several local dup slots. An invalid next description leaves no entry.
    {
        let mut partial = ScopedOwner::default();
        partial.0.inherit(fd).ok()?;
        partial.0.inherit(fd).ok()?;
        if partial.0.inherit(FileDescriptor::MAX) != Err(VfsError::InvalidDescriptor)
            || partial.0.local_count(FileDescriptor::MAX).is_some()
            || partial.0.release_all() != 1
            || partial.0.release_all() != 0 {
            return None;
        }
    }

    // Roll back a local slot from a separately retained description. Neither
    // a duplicate target nor a new target may close the still-external ref.
    {
        let incoming = SeparateRetain::acquire(fd)?;
        let first = child.0.attach_local(fd);
        let last = child.0.detach_local(fd);
        if first || last != Some(false) || child.0.local_count(fd) != Some(2) {
            return None;
        }
        drop(incoming);

        let incoming = SeparateRetain::acquire(fd)?;
        let mut new_owner = ScopedOwner::default();
        let first = new_owner.0.attach_local(fd);
        let last = new_owner.0.detach_local(fd);
        if !first || last != Some(true) || new_owner.0.local_count(fd).is_some() {
            return None;
        }
        drop(incoming);
    }

    // Commit a duplicate: the extra incoming global ref is released once,
    // leaving a third local slot on the already-existing owner reference.
    {
        let extra = SeparateRetain::acquire(fd)?;
        if child.0.attach_local(fd) || child.0.local_count(fd) != Some(3) {
            return None;
        }
        drop(extra);
    }

    // Ordinary close of one dup is accounting only. The last source slot
    // requests exactly one global close after the owner lock/borrow ends.
    if source.0.detach_local(fd) != Some(false) || source.0.detach_local(fd) != Some(true)
        || source.0.detach_local(fd).is_some() {
        return None;
    }
    vfs::close_fd(fd).ok()?;
    if vfs::pin_file(fd).is_err() || source.0.release_all() != 0 {
        return None;
    }

    // A distinct owner retains the VFS id until all its dup slots retire.
    if child.0.release_all() != 1 || child.0.release_all() != 0
        || !matches!(vfs::pin_file(fd), Err(VfsError::InvalidDescriptor)) {
        return None;
    }
    // The pinned actual backend description remains readable after the last
    // numeric id has retired. Its final Arc drop releases the backend handle.
    if pin.read_at(0, &mut bytes[..length]).ok()? != length
        || bytes[..length] != expected[..length] {
        return None;
    }
    drop(pin);
    let end_count = vfs::get_vfs()?.open_file_count();
    if end_count != namespace_count || vfs::root_memfs_stats().open_handles != handles {
        return None;
    }
    Some(())
}
