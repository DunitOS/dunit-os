//! One global VFS reference per open description per owner.
//!
//! Local descriptor slots and their authority are owned by the caller (a
//! Process on x86, or a scoped private bootstrap owner on ARM). Dup slots
//! share an underlying open file and offset without a second global retain.
//! Mutating this ledger is pure accounting: backend retirement is explicitly
//! deferred until the task/owner lock has been released.
use alloc::collections::BTreeMap;
use super::vfs::{self, FileDescriptor, Result, VfsError};

#[derive(Default)]
pub(crate) struct OwnerRefs {
    local: BTreeMap<FileDescriptor, u32>,
}

impl OwnerRefs {
    /// Record a local slot. True means the owner's first slot for this
    /// description: the caller must already own its global reference (fresh
    /// open, or transferred retain). False means a local duplicate; a separate
    /// transferred retain in that case must be closed after commit.
    pub(crate) fn attach_local(&mut self, fd: FileDescriptor) -> bool {
        let count = self.local.entry(fd).or_insert(0);
        let first = *count == 0;
        *count = count.checked_add(1).expect("owner descriptor count exceeds u32");
        first
    }

    /// Remove one local slot. Return Some(true) on the last slot (global close
    /// owed), Some(false) for a remaining slot, or None for a missing slot.
    /// On IPC rollback the queue still owns its reference: undo the accounting
    /// but do not close that reference.
    pub(crate) fn detach_local(&mut self, fd: FileDescriptor) -> Option<bool> {
        let count = self.local.get_mut(&fd)?;
        *count -= 1;
        if *count == 0 {
            self.local.remove(&fd);
            Some(true)
        } else {
            Some(false)
        }
    }

    pub(crate) fn local_count(&self, fd: FileDescriptor) -> Option<u32> {
        self.local.get(&fd).copied()
    }

    /// Inheritance creates a global reference only for the first local slot.
    /// The caller prepares the entire incoming owner outside task locks; on a
    /// failed partial inheritance retire that incoming ledger, not the source.
    pub(crate) fn inherit(&mut self, fd: FileDescriptor) -> Result<()> {
        if self.local_count(fd).is_none() {
            vfs::get_vfs().ok_or(VfsError::InvalidDescriptor)?.retain(fd)?;
        }
        self.attach_local(fd);
        Ok(())
    }

    /// Release a detached owner's distinct descriptions, once each, outside
    /// any owner/namespace lock. Not a Drop impl: an attached Process ledger
    /// must never implicitly enter VFS or call a backend under task locks.
    pub(crate) fn release_all(&mut self) -> usize {
        let local = core::mem::take(&mut self.local);
        let count = local.len();
        for (fd, _) in local {
            let _ = vfs::close_fd(fd);
        }
        count
    }
}

#[cfg(any(test, target_arch = "aarch64"))]
#[path = "owner_refs_smoke.rs"]
mod smoke;
#[cfg(any(test, target_arch = "aarch64"))]
pub(crate) use smoke::check_owner_lifecycle;
