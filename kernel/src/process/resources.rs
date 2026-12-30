//! Owned cleanup batches: extraction borrows a Process, release never does.
use super::*;

/// Own a removed capability until another task installs it. Shared frames
/// carry a registry reference that an ordinary HandleObject drop cannot release.
pub(crate) struct TransferredHandle {
    payload: Option<crate::handle::HandleEntry>,
}

impl TransferredHandle {
    pub(super) fn new(entry: crate::handle::HandleEntry) -> Self {
        Self { payload: Some(entry) }
    }

    pub(crate) fn install(&mut self, target: &mut Process, rights: u32) -> Handle {
        let entry = self.payload.take().expect("transfer already installed");
        target.handle_table.insert(entry.object, entry.rights & rights)
    }

    pub(crate) fn finish_source(&mut self, source: &mut Process, handle: Handle) {
        source.handle_table.finish_transfer(handle, self.payload.take());
    }
}

impl Drop for TransferredHandle {
    fn drop(&mut self) {
        if let Some(crate::handle::HandleEntry { object: HandleObject::SharedFrames { id }, .. }) = self.payload.take() {
            shared_vm_release(id, 1);
        }
    }
}

#[derive(Default)]
pub(super) struct RetiredResources {
    pub(super) endpoints: Vec<Arc<crate::pty::Endpoint>>,
    pub(super) local_packets: Vec<Arc<crate::local_packet::Endpoint>>,
    pub(super) sealed_buffers: Vec<Arc<SealedBuffer>>,
    pub(super) net_devices: Vec<Arc<crate::handle::NetDevice>>,
    pub(super) files: Vec<Arc<crate::fs::file_cap::FileCapability>>,
    shared_backings: Vec<Arc<SharedBacking>>,
}

impl Process {
    pub(super) fn retire_shared_vm(&mut self, id: u64, count: usize) {
        if let Some(backing) = shared_vm::detach(id, count) {
            self.retired_resources.shared_backings.push(backing);
        }
    }

    pub(super) fn retire_fd(&mut self, mut entry: FdEntry) {
        if let Some(endpoint) = entry.terminal.take() {
            self.retired_resources.endpoints.push(endpoint);
        }
        if let Some(endpoint) = entry.local_packet.take() {
            self.retired_resources.local_packets.push(endpoint);
        }
        if let Some(buffer) = entry.sealed_buffer.take() {
            self.retired_resources.sealed_buffers.push(buffer);
        }
    }

    pub(super) fn take_retired_resources(&mut self) -> RetiredResources {
        core::mem::take(&mut self.retired_resources)
    }
}

#[derive(Default)]
pub(super) struct FdResources {
    entries: DescriptorSlots<FdEntry>,
    refs: crate::fs::owner_refs::OwnerRefs,
}

impl FdResources {
    pub(super) fn release(mut self) -> usize {
        self.clear()
    }

    fn clear(&mut self) -> usize {
        for (_, entry) in core::mem::take(&mut self.entries) {
            match entry.target {
                FdTarget::Pipe { id, write } => {
                    if crate::pipe::release(id, write) {
                        wake_pipe_waiters(id);
                    }
                }
                // Driver close checks generation and is idempotent across dup slots.
                FdTarget::Packet { generation, .. } => crate::drivers::net::packet::close(generation),
                FdTarget::NetSocket { .. } | FdTarget::NetService { .. } => {
                    crate::syscall::net_socket::close(entry.target);
                }
                FdTarget::WaitSet { id } => {
                    crate::wait_set::destroy(id);
                }
                FdTarget::Vfs(_)
                | FdTarget::LocalPacket
                | FdTarget::SealedBuffer
                | FdTarget::Stdin
                | FdTarget::Stdout
                | FdTarget::Stderr
                | FdTarget::DisplayFence { .. } => {}
            }
        }
        // One VFS reference per distinct description, irrespective of dup count.
        self.refs.release_all()
    }

    fn inherited(entries: &[(u32, FdEntry)]) -> Result<Self, ProcessError> {
        let mut result = Self::default();
        for (fd, entry) in entries {
            let slot = DescriptorSlot::new(*fd).ok_or(ProcessError::InvalidFd)?;
            if result.entries.contains_key(fd) || (entry.target.owner_bound()
                && !(entry.target == FdTarget::LocalPacket && entry.cloexec && entry.local_packet.is_some())) {
                return Err(ProcessError::InvalidFd);
            }
            if let FdTarget::Vfs(vfs_fd) = entry.target {
                result.refs.inherit(vfs_fd).map_err(|_| ProcessError::InvalidFd)?;
            }
            if let FdTarget::Pipe { id, write } = entry.target {
                crate::pipe::retain(id, write);
            }
            assert!(result.entries.install(slot, entry.clone()).is_none());
        }
        Ok(result)
    }
}
impl Drop for FdResources {
    fn drop(&mut self) {
        self.clear();
    }
}

/// Process table lookup/mutation is separate from VFS retention and rollback.
pub fn inherit_process_fds(pid: ProcessId, entries: &[(u32, FdEntry)]) -> Result<(), ProcessError> {
    let mut incoming = FdResources::inherited(entries)?;
    let outgoing = with_process_mut(pid, |child| {
        core::mem::swap(&mut child.fd_table, &mut incoming.entries);
        core::mem::swap(&mut child.vfs_fd_refs, &mut incoming.refs);
        Ok(incoming)
    })?;
    outgoing.release();
    Ok(())
}

pub(super) struct VmResources {
    pid: ProcessId,
    address_space: Option<Arc<SpinLock<AddressSpace>>>,
    pages: BTreeMap<usize, SharedPage>,
    owned: Vec<u64>,
    handles: Vec<HandleObject>,
    cached_pages: BTreeMap<usize, PhysicalAddress>,
    lazy_vmas: Vec<lazy_vma::LazyVma>,
    retired_lazy: lazy_vma::RetiredLazy,
}
impl Drop for VmResources {
    fn drop(&mut self) {
        // Callers must switch away from the old address space before extraction.
        drop(self.address_space.take());
        crate::pty::on_process_exit(self.pid);
        for (_, frame) in core::mem::take(&mut self.cached_pages) {
            crate::fs::page_cache::release_frame(frame);
        }
        drop(core::mem::take(&mut self.lazy_vmas));
        drop(core::mem::take(&mut self.retired_lazy));
        for (_, shared) in core::mem::take(&mut self.pages) {
            shared_vm_release(shared.id, 1);
        }
        for id in core::mem::take(&mut self.owned) {
            shared_vm_release(id, 1);
        }
        for object in core::mem::take(&mut self.handles) {
            match object {
                HandleObject::Display => crate::handle::release_display(self.pid),
                HandleObject::Input => crate::handle::release_input(self.pid),
                HandleObject::SharedFrames { id } => shared_vm_release(id, 1),
                HandleObject::NetDevice(device) => drop(device),
                HandleObject::NetRoot | HandleObject::NetConnect { .. } | HandleObject::File(_) | HandleObject::Memory(_)
                | HandleObject::Endpoint(_) => {}
            }
        }
    }
}
impl Process {
    /// Release the kernel's TLS reservation during teardown. Unlike the public
    /// munmap contract, an already removed page is normal: a process can unmap
    /// part or all of its TLS before the corresponding thread exits.
    pub(super) fn release_tls_allocation(&mut self, start: usize, length: usize) -> Result<(), ProcessError> {
        let end = vm_range_end(start, length)?;
        // An application may have replaced pages in the old reservation with
        // a guarded mapping. Retiring that reservation must also retire guard
        // metadata that would otherwise describe partly absent backing.
        self.guard_regions.retain(|usable, len| {
            let reserved_start = usable.saturating_sub(USER_PAGE_SIZE);
            let reserved_end = usable.saturating_add(*len).saturating_add(USER_PAGE_SIZE);
            start >= reserved_end || end <= reserved_start
        });
        for page in (start..end).step_by(USER_PAGE_SIZE) {
            self.address_space_mut().ok_or(ProcessError::NoAddressSpace)?
                .unmap_user_page(VirtualAddress(page))
                .map_err(|_| ProcessError::InvalidMemoryRange)?;
            if let Some(shared) = self.shared_pages.remove(&page) {
                self.retire_shared_vm(shared.id, 1);
            }
        }
        Ok(())
    }

    pub(super) fn take_fd_resources(&mut self) -> FdResources {
        FdResources {
            entries: core::mem::take(&mut self.fd_table),
            refs: core::mem::take(&mut self.vfs_fd_refs),
        }
    }
    pub(super) fn take_vm_resources(&mut self) -> VmResources {
        self.guard_regions.clear();
        self.tls_allocation = None;
        VmResources {
            pid: self.pid,
            address_space: self.address_space.take(),
            pages: core::mem::take(&mut self.shared_pages),
            owned: core::mem::take(&mut self.shared_owned),
            handles: self.handle_table.drain_objects(),
            cached_pages: core::mem::take(&mut self.cached_pages),
            lazy_vmas: core::mem::take(&mut self.lazy_vmas),
            retired_lazy: core::mem::take(&mut self.retired_lazy),
        }
    }
}

#[cfg(feature = "boot-smoke-tests")]
pub fn run_resource_cleanup_smoke() -> bool {
    fn check() -> Result<(), ProcessError> {
        use crate::fs::vfs::{get_vfs, OpenFlags};
        let mut owner = Process::new_kernel(allocate_pid());
        let flags = OpenFlags::from_bits(OpenFlags::READ_WRITE.bits() | OpenFlags::CREATE.bits());
        let fd = get_vfs()
            .ok_or(ProcessError::InvalidFd)?
            .open_at("/", "/tmp/resource-cleanup", flags)
            .map_err(|_| ProcessError::InvalidFd)?;
        let pfd = owner.open_vfs_fd(fd)?;
        super::lazy_vma::verify_file_fault_snapshot("/tmp/resource-cleanup");
        // Exercise the new common destination planner through the actual x86
        // Process: a self dup preserves its binding/CLOEXEC; a real duplicate
        // gets a fresh binding, cleared CLOEXEC and shared status/description.
        owner.fd_table.get_mut(&pfd).ok_or(ProcessError::InvalidFd)?.cloexec = true;
        let original_binding = owner.fd_table.get(&pfd).ok_or(ProcessError::InvalidFd)?.binding();
        if !matches!(owner.dup_fd(pfd, Some(pfd))?, (same, FdCleanup::None) if same == pfd)
            || !owner.fd_table.get(&pfd).is_some_and(|entry| entry.binding() == original_binding && entry.cloexec)
            || !matches!(owner.dup_fd(pfd, Some(MAX_PROCESS_FD)), Err(ProcessError::InvalidFd))
        {
            return Err(ProcessError::InvalidFd);
        }
        let (dup, cleanup) = owner.dup_fd(pfd, None)?;
        let duplicate = owner.fd_table.get(&dup).ok_or(ProcessError::InvalidFd)?;
        if !matches!(cleanup, FdCleanup::None)
            || duplicate.binding() == original_binding
            || duplicate.cloexec
            || !Arc::ptr_eq(&duplicate.status_arc(), &owner.fd_table.get(&pfd).ok_or(ProcessError::InvalidFd)?.status_arc())
        {
            return Err(ProcessError::InvalidFd);
        }
        let duplicate_binding = duplicate.binding();
        if !matches!(owner.dup_fd(pfd, Some(dup))?, (same, FdCleanup::None) if same == dup)
            || owner.fd_table.get_matching(dup, duplicate_binding).is_some()
        {
            return Err(ProcessError::InvalidFd);
        }
        // A failed partial inheritance must roll back its sole global retain,
        // without closing the original owner's description (including its dup).
        let invalid = [(3, FdEntry::vfs(fd)), (4, FdEntry::vfs(u32::MAX))];
        if FdResources::inherited(&invalid).is_ok() {
            return Err(ProcessError::InvalidFd);
        }
        if get_vfs().ok_or(ProcessError::InvalidFd)?.fstat(fd).is_err() {
            return Err(ProcessError::InvalidFd);
        }
        let inherited = FdResources::inherited(&owner.snapshot_fds())?;
        let detached = owner.take_fd_resources();
        if owner.fd_count() != 0 {
            return Err(ProcessError::InvalidFd);
        }
        // Dup descriptors release one global reference, not two.
        detached.release();
        if get_vfs().ok_or(ProcessError::InvalidFd)?.fstat(fd).is_err() {
            return Err(ProcessError::InvalidFd);
        }
        inherited.release();
        let mut vfs = get_vfs().ok_or(ProcessError::InvalidFd)?;
        if vfs.fstat(fd) != Err(crate::fs::vfs::VfsError::InvalidDescriptor) {
            return Err(ProcessError::InvalidFd);
        }
        vfs.remove_at("/", "/tmp/resource-cleanup")
            .map_err(|_| ProcessError::InvalidFd)?;
        drop(vfs);
        // Owner now contains no external resources; dropping it cannot reclose fd.
        drop(owner);
        let baseline = crate::fs::vfs::root_memfs_stats().open_handles;
        let child = create_user_process_record(String::from("[cleanup-smoke]"), true, false)?;
        let fd = get_vfs()
            .ok_or(ProcessError::InvalidFd)?
            .open_at("/", "/tmp/resource-kill", flags)
            .map_err(|_| ProcessError::InvalidFd)?;
        with_process_mut(child, |process| process.open_vfs_fd(fd))?;
        let cap = get_vfs()
            .ok_or(ProcessError::InvalidFd)?
            .open_capability("/", "/tmp/resource-kill", OpenFlags::READ)
            .map_err(|_| ProcessError::InvalidFd)?;
        with_process_mut(child, |process| {
            Ok(process.handle_create_file(cap, RIGHT_READ))
        })?;
        let pipe = crate::pipe::create();
        with_process_mut(child, |process| process.install_pipe_fd(pipe, true))?;
        if kill_process(child, 29)? {
            return Err(ProcessError::InvalidUserContext);
        }
        // Exit must release externally visible resources before the parent waits.
        let eof = matches!(
            crate::pipe::read(pipe, &mut [0u8; 1]),
            crate::pipe::PipeRead::Eof
        );
        crate::pipe::release(pipe, false);
        if !eof
            || get_vfs().ok_or(ProcessError::InvalidFd)?.fstat(fd).is_ok()
            || crate::fs::vfs::root_memfs_stats().open_handles != baseline
        {
            return Err(ProcessError::InvalidFd);
        }
        let waited = wait_for_child(child)?;
        if waited.code != 29 || process_exists(child) {
            return Err(ProcessError::NotChild);
        }
        get_vfs()
            .ok_or(ProcessError::InvalidFd)?
            .remove_at("/", "/tmp/resource-kill")
            .map_err(|_| ProcessError::InvalidFd)?;
        Ok(())
    }
    if check().and_then(|_| super::fd_retirement_smoke::check()).is_ok() {
        crate::memory::serial_write(
            "[PROCESS-RESOURCES] detach, dup, rollback, kill EOF/cap close before wait OK\r\n",
        );
        true
    } else {
        crate::memory::serial_write("[PROCESS-RESOURCES] FAIL\r\n");
        false
    }
}
