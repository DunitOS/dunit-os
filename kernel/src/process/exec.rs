//! Single-threaded exec commit, keeping the process and active HAL admission.
use super::*;
use crate::elf::PreparedExec;
use crate::fs::vfs;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Descriptor {
    fd: u32,
    identity: u64,
    target: FdTarget,
    cloexec: bool,
}
impl Descriptor {
    fn new(fd: u32, entry: &FdEntry) -> Self {
        Self { fd, identity: entry.identity, target: entry.target, cloexec: entry.cloexec }
    }
}

pub(crate) enum ExecError {
    Busy,
    Authority,
    Unsupported,
    NoMemory,
    Vfs(vfs::VfsError),
}

/// Snapshot only identities needed for preflight; actual surviving FdEntries
/// are neither copied nor reinstalled.
pub(crate) struct ExecStart {
    pid: ProcessId,
    task: registry::Task,
    cwd: String,
    descriptors: Vec<Descriptor>,
}

fn eligibility(
    table: &[ProcessRecord], process: &Process, pid: ProcessId, task: &registry::Task,
) -> Result<usize, ExecError> {
    let index = process_record_index(table, pid).ok_or(ExecError::Busy)?;
    let record = &table[index];
    if registry::verify(record, task).is_err() || record.owner.is_some()
        || process.pid != pid || process.is_kernel || record.state != ProcessState::Running
        || process.state != ProcessState::Running || record.wait_generation.is_some()
        || record.execution.active_cpu() != Some(crate::cpu::index())
        || record.execution.finalizing() || record.execution.pending_cancel().is_some()
        || table.iter().any(|entry| entry.owner == Some(pid))
        || crate::cpu::runtime().exit_requested.load(Ordering::Acquire)
        || crate::cpu::runtime().yield_requested.load(Ordering::Acquire)
        || process.exec_retirement.is_some()
    {
        return Err(ExecError::Busy);
    }
    if process.privileged || !process.handle_table.is_empty() || process.ipc_handles_enabled
        || process.net_helper_lease.blocks_exec(crate::clock::monotonic_ns()) || process.net_helper_claim.is_some() {
        return Err(ExecError::Authority);
    }
    if process.wait_set.is_some() || !process.shared_owned.is_empty() || !process.shared_pages.is_empty()
        || process.fd_table.values().any(|entry| entry.target.owner_bound())
    {
        return Err(ExecError::Unsupported);
    }
    Ok(index)
}

impl ExecStart {
    pub(crate) fn new() -> Result<Self, ExecError> {
        if unsafe { crate::hal::syscall_get_escape_active() } == 0 {
            return Err(ExecError::Busy);
        }
        let pid = current_entity_id().ok_or(ExecError::Busy)?;
        let task = registry::task(pid).map_err(|_| ExecError::Busy)?;
        let mut cwd = String::new();
        let mut descriptors = Vec::new();
        {
            let process = task.lock();
            {
                let table = process_table();
                eligibility(&table, &process, pid, &task)?;
            }
            cwd.try_reserve_exact(process.cwd.len()).map_err(|_| ExecError::NoMemory)?;
            cwd.push_str(&process.cwd);
            descriptors.try_reserve_exact(process.fd_table.len()).map_err(|_| ExecError::NoMemory)?;
            for (&fd, entry) in process.fd_table.iter() {
                descriptors.push(Descriptor::new(fd, entry));
            }
        }
        // Only the owning group can create a PTY master; admission below still
        // checks it has not acquired a sibling. Master IDs are not ordinary FDs.
        if crate::pty::has_master(pid) {
            return Err(ExecError::Authority);
        }
        for desc in &descriptors {
            if let FdTarget::Vfs(fd) = desc.target {
                let file = vfs::pin_file(fd).map_err(ExecError::Vfs)?;
                if file.stat().map_err(ExecError::Vfs)?.file_type == vfs::FileType::Device {
                    return Err(ExecError::Unsupported);
                }
            }
        }
        Ok(Self { pid, task, cwd, descriptors })
    }

    pub(crate) fn cwd(&self) -> &str {
        &self.cwd
    }

    pub(crate) fn commit(self, path: String, image: PreparedExec) -> Result<(), ExecError> {
        let active = dispatch::active_address_space_pin().ok_or(ExecError::Busy)?;
        let mut closed = Vec::new();
        closed.try_reserve_exact(self.descriptors.iter().filter(|desc| desc.cloexec).count())
            .map_err(|_| ExecError::NoMemory)?;
        {
            let mut process = self.task.lock();
            // The description reference counts must account for every slot.
            // Check outside the registry guard; the task is still locked.
            if !self.descriptors.iter().filter_map(|desc| match desc.target {
                FdTarget::Vfs(fd) if desc.cloexec => Some(fd),
                _ => None,
            }).all(|fd| {
                let count = self.descriptors.iter().filter(|desc| desc.target == FdTarget::Vfs(fd)).count();
                process.vfs_fd_refs.local_count(fd) == Some(count as u32)
            }) {
                return Err(ExecError::Busy);
            }
            let mut table = process_table();
            let index = eligibility(&table, &process, self.pid, &self.task)?;
            if process.cwd.as_str() != self.cwd || process.fd_table.len() != self.descriptors.len()
                || !process.address_space.as_ref().is_some_and(|space| Arc::ptr_eq(space, &active))
                || !process.fd_table.iter().zip(&self.descriptors)
                    .all(|((&fd, entry), snapshot)| Descriptor::new(fd, entry) == *snapshot)
            {
                return Err(ExecError::Busy);
            }
            let record = &mut table[index];
            // Irrevocable point. No allocation, backend I/O, explicit close,
            // or wait/wake follows while these locks are held.
            for desc in self.descriptors.iter().filter(|desc| desc.cloexec) {
                let entry = process.fd_table.remove(&desc.fd).expect("preflight descriptor");
                let last_vfs = if let FdTarget::Vfs(fd) = entry.target {
                    process.vfs_fd_refs.detach_local(fd).expect("preflight VFS count")
                } else { false };
                closed.push(Closed { entry, last_vfs });
            }

            let old = ExecRetirement {
                _old_path: core::mem::replace(&mut record.path, path),
                space: process.address_space.replace(image.address_space),
                _fpu: core::mem::replace(&mut process.fpu_state, image.fpu_state),
                _guard_regions: core::mem::take(&mut process.guard_regions),
                _tls_image: core::mem::replace(&mut process.tls_image, image.tls_image),
                cached_pages: core::mem::take(&mut process.cached_pages),
                lazy_vmas: core::mem::take(&mut process.lazy_vmas),
                retired_lazy: core::mem::take(&mut process.retired_lazy),
                closed,
            };
            process.net_helper_lease = super::helper_lease::Lease::new();
            process.fs_base = image.fs_base;
            // Do not touch the previous user TID address or wake its futex.
            process.clear_child_tid = 0;
            process.context = image.context;
            process.entry_argc = image.context.rdi as usize;
            process.entry_argv = image.context.rsi as usize;
            process.entry_envp = image.context.rdx as usize;
            process.next_mmap_addr = image.next_mmap_addr;
            process.tls_mem_size = image.tls_mem_size;
            process.tls_align = image.tls_align;
            process.tls_allocation = image.tls_allocation;
            process.shared_signals.lock().reset_for_exec();
            process.signal_state.reset_for_exec();
            process.exec_retirement = Some(old);
            process.state = ProcessState::Ready;
            record.state = ProcessState::Ready;
        }
        // The current HAL frame still pins the old root/FPU/stack. The
        // scheduler, not this handler, will restore CR3 and enqueue the PID.
        let runtime = crate::cpu::runtime();
        runtime.exec_handoff.store(true, Ordering::Release);
        runtime.yield_requested.store(true, Ordering::Release);
        runtime.schedule_hint.store(self.pid.0, Ordering::Release);
        Ok(())
    }
}

struct Closed {
    entry: FdEntry,
    last_vfs: bool,
}

pub(super) struct ExecRetirement {
    _old_path: String,
    space: Option<Arc<SpinLock<AddressSpace>>>,
    _fpu: Arc<FpuState>,
    _guard_regions: BTreeMap<usize, usize>,
    _tls_image: Vec<u8>,
    cached_pages: BTreeMap<usize, PhysicalAddress>,
    lazy_vmas: Vec<lazy_vma::LazyVma>,
    retired_lazy: lazy_vma::RetiredLazy,
    closed: Vec<Closed>,
}

impl Drop for ExecRetirement {
    fn drop(&mut self) {
        // Only the dispatcher can retire: restore CR3/FPU policy before drop.
        drop(self.space.take());
        for (_, frame) in core::mem::take(&mut self.cached_pages) {
            crate::fs::page_cache::release_frame(frame);
        }
        drop(core::mem::take(&mut self.lazy_vmas));
        drop(core::mem::take(&mut self.retired_lazy));
        let wake = !self.closed.is_empty();
        for closed in self.closed.drain(..) {
            match closed.entry.target {
                FdTarget::Vfs(fd) if closed.last_vfs => { let _ = vfs::close_fd(fd); }
                FdTarget::Pipe { id, write } => {
                    if crate::pipe::release(id, write) { wake_pipe_waiters(id); }
                }
                _ => {}
            }
            // Arc<PTY slave> drops here, never under a task or registry lock.
        }
        if wake { wake_poll_waiters(); }
    }
}
