//! Descriptor transactions; external owners retire after the task scope.
use super::*;

impl Process {
    /// Register a freshly opened VFS descriptor as a new process fd and count a
    /// reference to it.
    pub fn open_vfs_fd(
        &mut self,
        vfs_fd: crate::fs::vfs::FileDescriptor,
    ) -> Result<ProcessFd, ProcessError> {
        let pfd = self.allocate_fd(FdEntry::vfs(vfs_fd))?;
        self.vfs_fd_refs.attach_local(vfs_fd);
        Ok(pfd)
    }

    /// Install a pipe end as a new process fd. The pipe's end refcount is set by
    /// `crate::pipe::create` for the two initial fds, so this does not retain.
    pub fn install_pipe_fd(&mut self, id: u64, write: bool) -> Result<ProcessFd, ProcessError> {
        self.allocate_fd(FdEntry::pipe(id, write))
    }

    /// Publish both already-initialized pipe ends in one owner scope.
    /// The caller still owns both registry references if planning fails.
    pub(crate) fn install_pipe_pair(&mut self, read: FdEntry, write: FdEntry) -> Result<[ProcessFd; 2], ProcessError> {
        let slots = match self.fd_table.first_free_pair() {
            Ok(slots) => slots,
            Err(_) => {
                self.retire_fd(read);
                self.retire_fd(write);
                return Err(ProcessError::FdTableFull);
            }
        };
        // Exclusive Process access proves both slots remain vacant. The
        // existing initial registry references are consumed without retains.
        assert!(self.fd_table.install(slots[0], read).is_none());
        assert!(self.fd_table.install(slots[1], write).is_none());
        Ok([slots[0].number(), slots[1].number()])
    }

    /// Drop a process fd, returning any follow-up the syscall layer must do
    /// (close a VFS file whose last reference went away, or wake a pipe end).
    pub fn drop_fd(&mut self, fd: ProcessFd) -> Result<FdCleanup, ProcessError> {
        let entry = self.fd_table.remove(&fd).ok_or(ProcessError::InvalidFd)?;
        self.fd_wakeup_pending = true;
        let cleanup = self.release_target(entry.target);
        self.retire_fd(entry);
        Ok(cleanup)
    }

    fn release_target(&mut self, target: FdTarget) -> FdCleanup {
        match target {
            FdTarget::Vfs(vfs_fd) => {
                if self.vfs_fd_refs.detach_local(vfs_fd) == Some(true) {
                    return FdCleanup::CloseVfs(vfs_fd);
                }
                FdCleanup::None
            }
            FdTarget::Pipe { id, write } => {
                if crate::pipe::release(id, write) {
                    FdCleanup::WakePipe(id)
                } else {
                    FdCleanup::None
                }
            }
            FdTarget::Packet { generation, .. } => {
                if self.fd_table.values().any(|entry| entry.target == target) {
                    FdCleanup::None
                } else {
                    FdCleanup::ClosePacket(generation)
                }
            }
            FdTarget::NetSocket { .. } | FdTarget::NetService { .. } => {
                if self.fd_table.values().any(|entry| entry.target == target) {
                    FdCleanup::None
                } else {
                    FdCleanup::CloseSocket(target)
                }
            }
            FdTarget::WaitSet { id } => {
                if self.fd_table.values().any(|entry| entry.target == target) {
                    FdCleanup::None
                } else {
                    FdCleanup::CloseWaitSet(id)
                }
            }
            FdTarget::Stdin | FdTarget::Stdout | FdTarget::Stderr | FdTarget::DisplayFence { .. } | FdTarget::LocalPacket | FdTarget::SealedBuffer => {
                FdCleanup::None
            }
        }
    }

    fn retain_target(&mut self, target: FdTarget) {
        match target {
            FdTarget::Vfs(vfs_fd) => {
                self.vfs_fd_refs.attach_local(vfs_fd);
            }
            FdTarget::Pipe { id, write } => crate::pipe::retain(id, write),
            FdTarget::Stdin
            | FdTarget::Stdout
            | FdTarget::Stderr
            | FdTarget::LocalPacket
            | FdTarget::SealedBuffer
            | FdTarget::Packet { .. }
            | FdTarget::NetSocket { .. }
            | FdTarget::NetService { .. }
            | FdTarget::WaitSet { .. }
            | FdTarget::DisplayFence { .. } => {}
        }
    }

    /// dup / dup2. `newfd = None` picks the lowest free fd (dup); `Some(nf)`
    /// targets exactly `nf` (dup2), releasing whatever it held first. Returns the
    /// new fd plus the cleanup for a displaced dup2 target.
    pub fn dup_fd(
        &mut self,
        oldfd: ProcessFd,
        newfd: Option<ProcessFd>,
    ) -> Result<(ProcessFd, FdCleanup), ProcessError> {
        let slot = match self.fd_table.dup_destination(oldfd, newfd, 0..MAX_PROCESS_FD) {
            Ok(descriptor_slots::DupDestination::Same) => return Ok((oldfd, FdCleanup::None)),
            Ok(descriptor_slots::DupDestination::Install(slot)) => slot,
            Err(error) => return Err(match error {
                SlotError::Invalid => ProcessError::InvalidFd,
                SlotError::Full => ProcessError::FdTableFull,
            }),
        };
        // Plan before taking another owner reference. Explicit dup2
        // replacement retains the original target before retiring the old one.
        let mut entry = self.fd_table.get(&oldfd).ok_or(ProcessError::InvalidFd)?.clone();
        entry.cloexec = false;
        self.retain_target(entry.target);
        let cleanup = match self.fd_table.install(slot, entry) {
            Some(old) => {
                let cleanup = self.release_target(old.target);
                self.retire_fd(old);
                cleanup
            }
            None => FdCleanup::None,
        };
        if newfd.is_some() {
            self.fd_wakeup_pending = true;
        }
        Ok((slot.number(), cleanup))
    }

    pub fn allocate_fd(&mut self, entry: FdEntry) -> Result<ProcessFd, ProcessError> {
        self.allocate_fd_from(entry, 0)
    }
    pub fn allocate_fd_from(&mut self, entry: FdEntry, minimum: u32) -> Result<ProcessFd, ProcessError> {
        let slot = match self.fd_table.first_free(minimum) {
            Ok(slot) => slot,
            Err(error) => {
                self.retire_fd(entry);
                return Err(match error {
                    SlotError::Invalid => ProcessError::InvalidFd,
                    SlotError::Full => ProcessError::FdTableFull,
                });
            }
        };
        // Exclusive Process access proves this selected slot is still empty.
        assert!(self.fd_table.install(slot, entry).is_none());
        Ok(slot.number())
    }
    pub fn duplicate_from(&mut self, oldfd: u32, minimum: u32, cloexec: bool) -> Result<u32, ProcessError> {
        let slot = self.fd_table.dup_from_minimum(oldfd, minimum, 0..MAX_PROCESS_FD)
            .map_err(|error| match error {
                SlotError::Invalid => ProcessError::InvalidFd,
                SlotError::Full => ProcessError::FdTableFull,
            })?;
        let mut entry = self.fd_table.get(&oldfd).ok_or(ProcessError::InvalidFd)?.clone();
        entry.cloexec = cloexec;
        let target = entry.target;
        assert!(self.fd_table.install(slot, entry).is_none());
        self.retain_target(target);
        Ok(slot.number())
    }
    pub fn bind_terminal(&mut self, endpoint: Arc<crate::pty::Endpoint>) {
        for entry in self.fd_table.values_mut() {
            if matches!(entry.target, FdTarget::Stdin | FdTarget::Stdout | FdTarget::Stderr) {
                if let Some(old) = entry.terminal.replace(endpoint.clone()) {
                    self.retired_resources.endpoints.push(old);
                }
            }
        }
        // Also defer the argument: all stdio slots may have been closed, so no
        // installed descriptor necessarily owns it when this method returns.
        self.retired_resources.endpoints.push(endpoint);
    }
    pub fn snapshot_fds(&self) -> Vec<(u32, FdEntry)> {
        self.fd_table.iter().map(|(&fd, entry)| (fd, entry.clone())).collect()
    }
    pub fn inheritable_fds(&self) -> Vec<(u32, FdEntry)> {
        self.fd_table.iter().filter_map(|(&fd, entry)| {
            if entry.target == FdTarget::LocalPacket {
                // A local endpoint may be the source of an explicit spawn
                // dup action but may never be inherited just because a slot
                // had its close-on-exec flag cleared in the parent.
                let mut explicit = entry.clone();
                explicit.cloexec = true;
                Some((fd, explicit))
            } else if entry.target.owner_bound() {
                None
            } else {
                Some((fd, entry.clone()))
            }
        }).collect()
    }
    pub fn set_cloexec(&mut self, fd: u32, value: bool) -> Result<(), ProcessError> {
        self.fd_table.get_mut(&fd).ok_or(ProcessError::InvalidFd)?.cloexec = value;
        Ok(())
    }
    pub fn install_fd(&mut self, fd: u32, entry: FdEntry) -> Result<FdCleanup, ProcessError> {
        let Some(slot) = DescriptorSlot::new(fd) else {
            self.retire_fd(entry);
            return Err(ProcessError::InvalidFd);
        };
        self.retain_target(entry.target);
        let cleanup = match self.fd_table.install(slot, entry) {
            Some(old) => {
                let cleanup = self.release_target(old.target);
                self.retire_fd(old);
                cleanup
            }
            None => FdCleanup::None,
        };
        self.fd_wakeup_pending = true;
        Ok(cleanup)
    }
    /// Adds a freshly opened VFS object at an exact descriptor, consuming its
    /// existing global reference (unlike an inherited reference).
    pub fn place_open_vfs_fd(&mut self, fd: u32, entry: FdEntry) -> Result<FdCleanup, ProcessError> {
        self.install_fd(fd, entry)
    }
    pub fn get_fd(&self, fd: ProcessFd) -> Option<&FdEntry> {
        self.fd_table.get(&fd)
    }

    /// Install an already-retained transferred descriptor (`IpcReceiveFd`).
    /// Returns the newly allocated slot plus an optional duplicate VFS fd to
    /// drop once outside task/process locks if this process already held a ref.
    pub(crate) fn install_transferred_fd(
        &mut self,
        entry: FdEntry,
    ) -> Result<(ProcessFd, Option<crate::fs::vfs::FileDescriptor>), ProcessError> {
        let target = entry.target;
        let fd = self.allocate_fd(entry)?;
        let extra_vfs_close = match target {
            FdTarget::Vfs(vfs_fd) => {
                if self.vfs_fd_refs.attach_local(vfs_fd) {
                    None
                } else {
                    Some(vfs_fd)
                }
            }
            _ => None,
        };
        self.fd_wakeup_pending = true;
        Ok((fd, extra_vfs_close))
    }

    /// Roll back descriptors allocated by `install_transferred_fd` before
    /// the IPC message was popped from the queue.
    pub(crate) fn rollback_transferred_fd(&mut self, fd: ProcessFd) {
        if let Some(mut entry) = self.fd_table.remove(&fd) {
            if let FdTarget::Vfs(vfs_fd) = entry.target {
                // The queue still owns the transferred reference on rollback.
                self.vfs_fd_refs.detach_local(vfs_fd);
            }
            let _ = entry.terminal.take();
        }
    }

}
