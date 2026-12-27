//! Opt-in native static application admission from the real read-only VFS.
//! No global Process/PID table, scheduler, ambient stdout or general syscall policy.
//! Trusted fixture metadata selects paths; the kernel contains no app names.
use super::{
    archive_handoff,
    early_irq::Watchdog,
    mmu::{self, Mmu, Probe, UserAccess},
    user_space::{UserAddressSpace, GUARD_START, MAX_IMAGE_BYTES, STACK_START, STACK_TOP, USER_END, USER_START},
};
use crate::{
    arch::vectors::{self, ExceptionFrame, TrapKind},
    descriptor_slots::{DescriptorBinding, DescriptorSlot, DescriptorSlots, DupDestination, SlotError},
    elf_decoder::{Architecture, ElfDecoder},
    fs::{memfs::MemFs, owner_refs::OwnerRefs, vfs::{self, FileHandle, FileSystem, OpenFile, OpenFlags, ReadOnlyFileGrant, VfsError}},
    initial_stack::{self, StackAbi, StackImage, StackRandom},
    native_call::{numbers::{Syscall, EBADF, EFAULT, EINVAL, ENOMEM, ENOSYS, EACCES, ENFILE, EIO, EOPNOTSUPP}, CallSite},
    native_cwd::{self, WorkingDirectory},
    native_file_meta::{self, StatRequest},
    native_fd_control::{DescriptorControl, CREATE_PIPE, READ},
    native_mmap::MmapRequest,
    native_fsck::{self, FsckRequest},
    native_read::{self, ReadRequest},
    native_write::{self, WriteRequest},
    pmm_pool::PhysicalMemoryManager,
    task_context::UserControlContext,
    task_identity::TaskIdentity,
    user_vm::{UserBounds, PAGE_SIZE, USER_MMAP_BASE},
};
use alloc::{sync::Arc, vec::Vec};
use core::{fmt::Write, sync::atomic::{AtomicU32, Ordering}};
use limine::memory_map::Entry;

const MAX_SELECTOR: usize = 512;
const MAX_CAPTURE: usize = 16 * 1024;
const MAX_TRAPS: usize = 128;
// Finite real job budget, independent of the unchanged per-user-entry
// watchdog. Kernel service time no longer consumes an entry quantum.
const MAX_JOB_NS:u64=8_000_000_000;
const MAX_GRANTED_OPEN: usize = 4;
// Same lower anonymous base as the x86 mapper; the private profile bounds
// its eager automatic allocator to a smaller, separately checked arena.
const HEAP_BASE: usize = USER_MMAP_BASE;
const HEAP_END: usize = HEAP_BASE + 8 * 1024 * 1024;

struct Selection<'a> {
    image: &'a str,
    input: &'a str,
    cwd: Option<&'a str>,
    read_grant: Option<&'a str>,
    diagnostic: bool,
}

fn selected_paths(bytes: &[u8]) -> Option<Selection<'_>> {
    if bytes.len() > MAX_SELECTOR || bytes.contains(&0) {
        return None;
    }
    let text = core::str::from_utf8(bytes).ok()?;
    let mut lines = text.lines();
    let version = lines.next()?;
    let image = lines.next()?;
    let input = lines.next()?;
    // V1 admits the original redirected stream job, starting in actual
    // namespace root. V2 additionally grants read-only directory metadata
    // lookup within a single trusted, canonical startup subtree.
    // V3 adds exactly one explicitly selected regular read-file authority;
    // it does not turn the V2 directory metadata scope into a file grant.
    let (cwd, read_grant, diagnostic) = match version {
        "DUNIT-PRIVATE-STATIC-APP-1" => (None, None, false),
        "DUNIT-PRIVATE-STATIC-APP-2" => (Some(lines.next()?), None, false),
        "DUNIT-PRIVATE-STATIC-APP-3" => (Some(lines.next()?), Some(lines.next()?), false),
        // Explicit private test expectation for a read-only diagnostic
        // without complete global providers. No added service or grant.
        "DUNIT-PRIVATE-DIAGNOSTIC-1" => (None, None, true),
        _ => return None,
    };
    if lines.next().is_some() || ![Some(image), Some(input), cwd, read_grant].into_iter().flatten().all(|p| {
        p.starts_with('/') && p.len() <= crate::exec_limits::MAX_ITEM_BYTES
            && p.bytes().all(|b| b.is_ascii_graphic())
    }) {
        return None;
    }
    Some(Selection { image, input, cwd, read_grant, diagnostic })
}

/// Scoped actual working directory alongside this execution's stream grants.
/// V1 has a real root cwd but no Chdir service. V2's original subtree stays
/// immutable even as the owner moves within it. No arbitrary file lookup.
struct DirectoryOwner {
    current: WorkingDirectory,
    scope: Option<WorkingDirectory>,
}
impl DirectoryOwner {
    fn open(requested: Option<&str>) -> Option<Self> {
        let root = WorkingDirectory::root();
        let startup = root.resolve(requested.unwrap_or("/"), |path| {
            vfs::stat_path(path).map_err(native_read::vfs_error_to_errno)
        }).ok()?;
        // Never allow a noncanonical, ambiguous or whole-namespace V2 grant.
        if requested.is_some_and(|path| path == "/" || path != startup.as_str()) {
            return None;
        }
        let scope = requested.map(|_| startup.clone());
        Some(Self { current: startup, scope })
    }

    fn chdir(&mut self, space: &UserAddressSpace<'_>, args: [u64; 6]) -> i64 {
        let Some(scope) = &self.scope else { return ENOSYS; };
        let path = match owned_path(space, args[0], args[1]) {
            Ok(path) => path,
            Err(error) => return error,
        };
        match self.current.resolve(&path, |normalized| {
            let base = scope.as_str();
            if normalized != base && !normalized.strip_prefix(base).is_some_and(|suffix| suffix.starts_with('/')) {
                return Err(EACCES);
            }
            vfs::stat_path(normalized).map_err(native_read::vfs_error_to_errno)
        }) {
            Ok(candidate) => { self.current = candidate; 0 }
            Err(error) => error,
        }
    }
}

/// Actual target authorities remain task-local. Numeric slot bindings and
/// their generations use the same common table as x86 Process.
enum ScopedTarget {
    Input(Arc<OpenFile>),
    // A real description from the pinned backend grant, never a global FD.
    Granted(Arc<GrantedDescription>),
    Output(FileHandle),
}
/// The real read-only backend description and its status are shared by all
/// aliases. Reopen creates a fresh object; a local flag belongs only to its
/// binding. This is not a writable VFS or an exec/spawn service.
struct GrantedDescription {
    file: Arc<OpenFile>,
    status: AtomicU32,
}
struct ScopedFd {
    identity: u64,
    cloexec: bool,
    target: ScopedTarget,
}
impl DescriptorBinding for ScopedFd {
    fn binding(&self) -> u64 { self.identity }
    fn set_binding(&mut self, identity: u64) { self.identity = identity; }
}

#[derive(Default)]
struct StreamRetirement {
    input_pins: usize,
    writers: usize,
    readers: usize,
    refs: usize,
    granted_pins: usize,
    grant_anchor: bool,
    all_closed: bool,
}

#[derive(Clone, Copy, Default)]
struct GrantStats {
    opened: usize,
    closed: usize,
    reclaimed: usize,
    reused: usize,
    retired_binding: [Option<u64>; MAX_GRANTED_OPEN],
    duplicated: usize,
    replaced: usize,
    self_dups: usize,
}

/// The table owns the actual input pin and two unmounted write handles.
/// The OwnerRefs ledger still owns one global VFS reference, not per-slot
/// grants. Separate private READ handles are only for capture readback.
struct Streams {
    slots: DescriptorSlots<ScopedFd>,
    refs: OwnerRefs,
    capture: MemFs,
    readers: [Option<FileHandle>; 2],
    file_grant: Option<ReadOnlyFileGrant>,
    grant_stats: Option<GrantStats>,
}
impl Streams {
    fn open(input_path: &str, grant: Option<(&str, &str)>) -> Option<Self> {
        let mut streams = Self {
            slots: DescriptorSlots::new(),
            refs: OwnerRefs::default(),
            capture: MemFs::new(),
            readers: [None; 2],
            file_grant: None,
            grant_stats: None,
        };
        if let Some((scope, path)) = grant {
            if !path.strip_prefix(scope).is_some_and(|suffix| suffix.starts_with('/')) {
                return None;
            }
            streams.file_grant = Some(vfs::grant_read_file(path).ok()?);
            streams.grant_stats = Some(GrantStats::default());
        }
        let fd = vfs::open_path("/", input_path, OpenFlags::READ).ok()?;
        if !streams.refs.attach_local(fd) {
            return None;
        }
        let input = vfs::pin_file(fd).ok()?;
        if input.stat().ok()?.file_type != vfs::FileType::File {
            return None;
        }
        let slot = streams.slots.first_free(0).ok()?;
        if slot.number() != 0 { return None; }
        assert!(streams.slots.install(slot, ScopedFd {
            identity: 0, cloexec: false, target: ScopedTarget::Input(input),
        }).is_none());
        // These paths only exist inside the owned unmounted capture backend.
        for (i, path) in ["/stdout", "/stderr"].into_iter().enumerate() {
            let flags = OpenFlags::from_bits(OpenFlags::WRITE.bits() | OpenFlags::CREATE.bits() | OpenFlags::EXCL.bits());
            let slot = streams.slots.first_free(0).ok()?;
            if slot.number() != i as u32 + 1 { return None; }
            let writer = streams.capture.open(path, flags).ok()?;
            assert!(streams.slots.install(slot, ScopedFd {
                identity: 0, cloexec: false, target: ScopedTarget::Output(writer),
            }).is_none());
            streams.readers[i] = Some(streams.capture.open(path, OpenFlags::READ).ok()?);
        }
        Some(streams)
    }

    fn input(&self, raw: u64) -> Option<&Arc<OpenFile>> {
        match &self.slots.get(&u32::try_from(raw).ok()?)?.target {
            ScopedTarget::Input(file) => Some(file),
            ScopedTarget::Granted(description) => Some(&description.file),
            ScopedTarget::Output(_) => None,
        }
    }

    fn writer(&self, raw: u64) -> Option<FileHandle> {
        match &self.slots.get(&u32::try_from(raw).ok()?)?.target {
            ScopedTarget::Output(writer) => Some(*writer),
            ScopedTarget::Input(_) | ScopedTarget::Granted(_) => None,
        }
    }

    fn granted(&self, raw: u64) -> Option<&Arc<OpenFile>> {
        match &self.slots.get(&slot_number(raw).ok()?)?.target {
            ScopedTarget::Granted(description) => Some(&description.file),
            _ => None,
        }
    }

    fn open_granted(&mut self, cwd: &str, path: &str, raw_flags: u64) -> Result<i64, i64> {
        let flags = u32::try_from(raw_flags).map_err(|_| EINVAL)?;
        let mode = OpenFlags::from_bits(flags & !(64 | 128));
        if !mode.is_valid() { return Err(EINVAL); }
        if mode != OpenFlags::READ { return Err(EACCES); }
        // Preserve V3's original Open contract: modifiers are not applied by
        // Open. Explicit Fcntl on the resulting owned description is separate.
        if flags & (64 | 128) != 0 { return Err(EOPNOTSUPP); }
        let grant = self.file_grant.as_ref().ok_or(ENOSYS)?;
        grant.authorize(cwd, path).map_err(native_read::vfs_error_to_errno)?;
        let slot = self.slots.first_free(3).map_err(|_| ENFILE)?;
        let index = slot.number() as usize - 3;
        if index >= MAX_GRANTED_OPEN { return Err(ENFILE); }
        let previous = self.grant_stats.as_ref().ok_or(EIO)?.retired_binding[index];
        // Real OpenFile creation on the pinned backend only after path and
        // local-capacity preflight. No global numeric descriptor is exposed.
        let file = grant.reopen().map_err(native_read::vfs_error_to_errno)?;
        let description = Arc::new(GrantedDescription { file, status: AtomicU32::new(READ) });
        assert!(self.slots.install(slot, ScopedFd {
            identity: 0, cloexec: false, target: ScopedTarget::Granted(description),
        }).is_none());
        if previous.is_some_and(|binding| self.slots.get_matching(slot.number(), binding).is_some()) {
            drop(self.slots.remove(&slot.number()));
            return Err(EIO);
        }
        let stats = self.grant_stats.as_mut().ok_or(EIO)?;
        stats.opened += 1;
        if previous.is_some() { stats.reused += 1; }
        Ok(i64::from(slot.number()))
    }

    fn dup_granted(&mut self, old: u64, new: u64) -> Result<i64, i64> {
        // Native Dup uses a signed second word; any negative value requests
        // lowest-free dup. Preserve that existing convention, not a Linux
        // dup3 ABI. Only authentic granted read slots may be duplicated.
        let old = slot_number(old)?;
        self.granted(u64::from(old)).ok_or(EBADF)?;
        let new = if (new as i64) < 0 { None } else { Some(slot_number(new)?) };
        let scope = 3..3 + MAX_GRANTED_OPEN as u32;
        let slot = match self.slots.dup_destination(old, new, scope) {
            Ok(DupDestination::Same) => {
                self.grant_stats.as_mut().ok_or(EIO)?.self_dups += 1;
                return Ok(i64::from(old));
            }
            Ok(DupDestination::Install(slot)) => slot,
            Err(SlotError::Invalid) => return Err(EBADF),
            Err(SlotError::Full) => return Err(ENFILE),
        };
        self.install_granted_alias(old, slot, false)
    }

    fn fcntl_granted(&mut self, fd: u64, command: u64, arg: u64) -> Result<i64, i64> {
        // Command 6 is a different syscall form, not a descriptor control.
        // This scope owns no pipe creation service or output pointer grant.
        if command == u64::from(CREATE_PIPE) { return Err(EOPNOTSUPP); }
        let fd = slot_number(fd)?;
        let entry = self.slots.get_mut(&fd).ok_or(EBADF)?;
        let ScopedTarget::Granted(description) = &entry.target else { return Err(EBADF); };
        let control = DescriptorControl::decode(u32::try_from(command).map_err(|_| EOPNOTSUPP)?, arg)?;
        match control {
            DescriptorControl::GetFlags => Ok(i64::from(entry.cloexec)),
            DescriptorControl::SetCloexec(value) => {
                entry.cloexec = value;
                Ok(0)
            }
            DescriptorControl::GetStatus => Ok(i64::from(description.status.load(Ordering::SeqCst))),
            DescriptorControl::SetStatus(update) => {
                // Same access-preserving status calculation as x86. These
                // read-only regular MemFS descriptions complete reads without
                // blocking. APPEND is observable status, never write access.
                let current = description.status.load(Ordering::SeqCst);
                description.status.store(update.apply(current), Ordering::SeqCst);
                Ok(0)
            }
            DescriptorControl::Duplicate { minimum, cloexec } => {
                let slot = self.slots.dup_from_minimum(fd, minimum, 3..3 + MAX_GRANTED_OPEN as u32)
                    .map_err(|error| match error {
                        SlotError::Invalid => EBADF,
                        SlotError::Full => ENFILE,
                    })?;
                self.install_granted_alias(fd, slot, cloexec)
            }
        }
    }

    fn install_granted_alias(&mut self, old: u32, slot: DescriptorSlot, cloexec: bool) -> Result<i64, i64> {
        let ScopedTarget::Granted(target) = &self.slots.get(&old).ok_or(EBADF)?.target else {
            return Err(EBADF);
        };
        let index = (slot.number() as usize).checked_sub(3).filter(|i| *i < MAX_GRANTED_OPEN).ok_or(EBADF)?;
        let stats = self.grant_stats.as_mut().ok_or(EIO)?;
        let previous = self.slots.get(&slot.number());
        if previous.is_some_and(|entry| !matches!(entry.target, ScopedTarget::Granted(_))) {
            return Err(EBADF);
        }
        let displaced_id = previous.map(DescriptorBinding::binding);
        let retired_id = stats.retired_binding[index];
        // Alias the same actual shared status and OpenFile (and therefore
        // the cursor), not a reopen or any global numeric FD. Clone before
        // replacement, so even dup2 over another alias cannot destroy it.
        let alias = ScopedFd { identity: 0, cloexec, target: ScopedTarget::Granted(Arc::clone(target)) };
        let displaced = self.slots.install(slot, alias);
        if displaced.as_ref().map(DescriptorBinding::binding) != displaced_id
            || displaced_id.is_some_and(|id| self.slots.get_matching(slot.number(), id).is_some())
            || retired_id.is_some_and(|id| self.slots.get_matching(slot.number(), id).is_some()) {
            return Err(EIO);
        }
        // Drop the actual displaced reference before success; the backend
        // description closes on its final Arc, not on every alias close.
        drop(displaced);
        stats.duplicated += 1;
        if let Some(id) = displaced_id {
            stats.replaced += 1;
            stats.retired_binding[index] = Some(id);
        } else if retired_id.is_some() {
            stats.reused += 1;
        }
        Ok(i64::from(slot.number()))
    }

    fn close_granted(&mut self, raw: u64) -> Result<(), i64> {
        let slot = slot_number(raw)?;
        let entry = self.slots.get(&slot).ok_or(EBADF)?;
        if !matches!(entry.target, ScopedTarget::Granted(_)) { return Err(EBADF); }
        let identity = entry.binding();
        let index = (slot as usize).checked_sub(3).filter(|i| *i < MAX_GRANTED_OPEN).ok_or(EBADF)?;
        // Retire the local reference before success (the actual backend
        // description is released when its final alias is gone).
        drop(self.slots.remove(&slot).ok_or(EBADF)?);
        if self.slots.get_matching(slot, identity).is_some() { return Err(EIO); }
        let stats = self.grant_stats.as_mut().ok_or(EIO)?;
        stats.closed += 1;
        stats.retired_binding[index] = Some(identity);
        Ok(())
    }

    fn write(&mut self, slot: u64, bytes: &[u8]) -> Result<usize, VfsError> {
        let writer = self.writer(slot).ok_or(VfsError::InvalidDescriptor)?;
        let size = self.capture.stat_handle(writer)?.size;
        if size.checked_add(bytes.len()).is_none_or(|end| end > MAX_CAPTURE) {
            return Err(VfsError::FileTooBig);
        }
        self.capture.write(writer, bytes)
    }

    fn output(&mut self, index: usize) -> Option<Vec<u8>> {
        let writer = self.writer(u64::try_from(index).ok()?.checked_add(1)?)?;
        let reader = *self.readers.get(index)?.as_ref()?;
        let size = self.capture.stat_handle(writer).ok()?.size;
        if size > MAX_CAPTURE || self.capture.seek(writer, 0, 1).ok()? != size as u64 {
            return None;
        }
        let mut out = Vec::new();
        out.try_reserve_exact(size).ok()?;
        out.resize(size, 0);
        if self.capture.read(reader, &mut out).ok()? != size
            || self.capture.read(reader, &mut [0u8; 1]).ok()? != 0
        {
            return None;
        }
        Some(out)
    }

    // One cleanup path for full and partially constructed owners. Move the
    // owned table out before releasing backend resources; no table mutation
    // or external callback runs across a borrowed target.
    fn retire_all(&mut self) -> StreamRetirement {
        let mut retired = StreamRetirement { all_closed: true, ..Default::default() };
        for (_, entry) in core::mem::take(&mut self.slots) {
            match entry.target {
                ScopedTarget::Input(file) => {
                    drop(file);
                    retired.input_pins += 1;
                }
                ScopedTarget::Granted(file) => {
                    drop(file);
                    retired.granted_pins += 1;
                }
                ScopedTarget::Output(handle) => {
                    retired.all_closed &= self.capture.close(handle).is_ok();
                    retired.writers += 1;
                }
            }
        }
        // Every actual input pin is gone before closing the ledger ref.
        retired.refs = self.refs.release_all();
        // Direct backend grant opens and its actual pin have no global FD
        // ledger entry. They are all dropped before root handle accounting.
        retired.grant_anchor = self.file_grant.take().is_some();
        for handle in self.readers.iter_mut() {
            if let Some(handle) = handle.take() {
                retired.all_closed &= self.capture.close(handle).is_ok();
                retired.readers += 1;
            }
        }
        retired.all_closed &= self.capture.stats().open_handles == 0;
        retired
    }

    fn close(&mut self) -> Option<()> {
        // Standard stream slots are still exactly the three original grants;
        // every extra granted description is bounded, genuinely owned and
        // invalidated by the same local descriptor generation table.
        let count = self.slots.len();
        if !(3..=3 + MAX_GRANTED_OPEN).contains(&count)
            || !matches!(self.slots.get(&0)?.target, ScopedTarget::Input(_))
            || self.writer(1).is_none() || self.writer(2).is_none() {
            return None;
        }
        let mut observed = [(0u32, 0u64); 3 + MAX_GRANTED_OPEN];
        for (i, (&slot, entry)) in self.slots.iter().enumerate() {
            let id = entry.binding();
            if id == 0 || slot as usize >= 3 + MAX_GRANTED_OPEN
                || observed[..i].iter().any(|&(_, old)| old == id)
                || self.slots.get_matching(slot, id).is_none()
                || (slot >= 3 && !matches!(entry.target, ScopedTarget::Granted(_))) {
                return None;
            }
            observed[i] = (slot, id);
        }
        let expected_anchor = self.file_grant.is_some();
        let retired = self.retire_all();
        if !retired.all_closed || retired.input_pins != 1 || retired.writers != 2
            || retired.readers != 2 || retired.refs != 1 || self.slots.len() != 0
            || retired.granted_pins != count - 3 || retired.grant_anchor != expected_anchor
            || observed[..count].iter().any(|&(slot, id)| self.slots.get_matching(slot, id).is_some()) {
            return None;
        }
        if let Some(stats) = self.grant_stats.as_mut() {
            stats.reclaimed = retired.granted_pins;
            if !expected_anchor
                || stats.opened.checked_add(stats.duplicated)?
                    != stats.closed.checked_add(stats.replaced)?.checked_add(stats.reclaimed)? {
                return None;
            }
        } else if expected_anchor || retired.granted_pins != 0 {
            return None;
        }
        Some(())
    }

}
impl Drop for Streams {
    fn drop(&mut self) {
        self.retire_all();
    }
}

struct Arena {
    next: usize,
    mappings: usize,
}
impl Arena {
    fn map(&mut self, space: &mut UserAddressSpace<'_>, request: MmapRequest) -> Result<i64, i64> {
        let length = request.private_heap_length()?;
        let start = self.next;
        let end = start.checked_add(length).filter(|end| *end <= HEAP_END).ok_or(ENOMEM)?;
        // Actual inactive-root mapping transaction, never fabricated success.
        // The entire image was checked disjoint from this arena before entry.
        if length == 0 || (start..end).step_by(PAGE_SIZE).any(|p| space.page(p).is_some()) {
            return Err(EINVAL);
        }
        space.map_region(start..end, UserAccess::ReadWrite, start, &[]).ok_or(ENOMEM)?;
        self.next = end;
        self.mappings += 1;
        Ok(start as i64)
    }
}
fn checked_range(address: u64, length: usize) -> Result<(), i64> {
    let a = usize::try_from(address).map_err(|_| EFAULT)?;
    UserBounds::new(USER_START).span(a, length).map(|_| ()).ok_or(EFAULT)
}
fn slot_number(raw: u64) -> Result<u32, i64> {
    let fd = u32::try_from(raw).map_err(|_| EBADF)?;
    DescriptorSlot::new(fd).map(|slot| slot.number()).ok_or(EBADF)
}

fn owned_path(space: &UserAddressSpace<'_>, address: u64, len: u64) -> Result<alloc::string::String, i64> {
    native_cwd::copy_user_path(len as usize, |len| {
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(len).map_err(|_| ENOMEM)?;
        bytes.resize(len, 0);
        if len != 0 { space.copy_from_user(address as usize, &mut bytes).ok_or(EFAULT)?; }
        Ok(bytes)
    })
}

fn scoped_open(space: &UserAddressSpace<'_>, streams: &mut Streams, cwd: &str, args: [u64;6]) -> i64 {
    owned_path(space, args[0], args[1])
        .and_then(|path| streams.open_granted(cwd, &path, args[2]))
        .unwrap_or_else(|e| e)
}

fn scoped_stat(space: &mut UserAddressSpace<'_>, streams: &Streams, cwd: &str, args: [u64;6]) -> i64 {
    let path = match owned_path(space, args[0], args[1]) {
        Ok(path) => path,
        Err(error) => return error,
    };
    let request = match StatRequest::validate(args[2], checked_range) {
        Ok(request) => request,
        Err(error) => return error,
    };
    let Some(grant) = &streams.file_grant else { return ENOSYS; };
    if let Err(error) = grant.authorize(cwd, &path) {
        return native_read::vfs_error_to_errno(error);
    }
    request.report(|| grant.stat(), |address, bytes| space.copy_to_user(address as usize, bytes).ok_or(EFAULT))
}

fn scoped_fstat(space: &mut UserAddressSpace<'_>, streams: &Streams, args: [u64;6]) -> i64 {
    if slot_number(args[0]).is_err() { return EBADF; }
    let request = match StatRequest::validate(args[1], checked_range) {
        Ok(request) => request,
        Err(error) => return error,
    };
    request.report(
        || streams.granted(args[0]).ok_or(VfsError::InvalidDescriptor)?.stat(),
        |address, bytes| space.copy_to_user(address as usize, bytes).ok_or(EFAULT),
    )
}

fn scoped_seek(streams: &Streams, args: [u64;6]) -> i64 {
    if slot_number(args[0]).is_err() { return EBADF; }
    let Some(file) = streams.granted(args[0]) else { return EBADF; };
    let Ok(whence) = u32::try_from(args[2]) else { return EINVAL; };
    native_file_meta::seek_open_file(args[1] as i64, whence, || Ok(file.clone()))
}

fn stream_read(space: &mut UserAddressSpace<'_>, streams: &Streams, args: [u64;6]) -> i64 {
    let Some(input) = streams.input(args[0]) else { return EBADF; };
    let request = match ReadRequest::validate(args[1], args[2] as usize, checked_range) {
        Ok(request) => request,
        Err(error) => return error,
    };
    native_read::read_open_file(request, || Ok(input.clone()), |address, bytes| space.copy_to_user(address as usize, bytes).ok_or(EFAULT))
}
fn stream_write(space: &UserAddressSpace<'_>, streams: &mut Streams, args: [u64;6]) -> i64 {
    if streams.writer(args[0]).is_none() { return EBADF; }
    match WriteRequest::from_user(args[1], args[2] as usize, |address, count| {
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(count).map_err(|_| ENOMEM)?;
        bytes.resize(count, 0);
        space.copy_from_user(address as usize, &mut bytes).ok_or(EFAULT)?;
        Ok(bytes)
    }) {
        Ok(request) => native_write::write_owned(&request, |bytes| streams.write(args[0], bytes)),
        Err(error) => error,
    }
}

fn print_capture(uart: &mut impl Write, name: &str, bytes: &[u8]) -> Option<()> {
    write!(uart, "[ARM-APP-CAPTURE] {} bytes={} hex=", name, bytes.len()).ok()?;
    for byte in bytes { write!(uart, "{byte:02x}").ok()?; }
    writeln!(uart).ok()
}

/// The actual owned task resource, not a detached proof-side slot. The
/// registry controls both admission and this exact backing's destruction.
struct RegisteredApp<'a> {
    space: UserAddressSpace<'a>,
    frame: ExceptionFrame,
    streams: Streams,
    directory: DirectoryOwner,
    arena: Arena,
    volume: Option<&'static [u8]>,
}
impl vectors::SwitchResources for RegisteredApp<'_> {
    fn root_and_frame(&mut self) -> Option<(usize, &mut ExceptionFrame)> {
        Some((self.space.root(), &mut self.frame))
    }
}

impl RegisteredApp<'_> {
    fn capture_and_close(&mut self) -> Option<(Vec<u8>, Vec<u8>)> {
        let out = self.streams.output(0)?;
        let err = self.streams.output(1)?;
        self.streams.close()?;
        Some((out, err))
    }
    fn valid_context(&self, root: usize) -> bool {
        self.space.root() == root
            && self.space.page(self.frame.elr as usize).map(|p| p.1)
                == Some(UserAccess::ReadExecute)
            && self
                .frame
                .sp_el0
                .checked_sub(1)
                .and_then(|sp| usize::try_from(sp).ok())
                .and_then(|sp| self.space.page(sp))
                .map(|p| p.1)
                == Some(UserAccess::ReadWrite)
    }
}

/// Actual loader shared by the standalone and explicit parent/child
/// qualification, with the same validated VFS/ELF/initial stack grants.
struct LoadedApp<'a> {
    app: RegisteredApp<'a>,
    canonical: alloc::string::String,
    image_bytes: usize,
    argc: usize,
    before: usize,
    heap_before: u64,
}

fn load_app<'a>(
    selection: Selection<'_>,
    fsck_volume: Option<&'static [u8]>,
    pool: &'a PhysicalMemoryManager,
    hhdm: usize,
) -> Option<LoadedApp<'a>> {
    let (canonical, image) = vfs::read_exec_image("/", selection.image, MAX_IMAGE_BYTES).ok()?;
    let directory = DirectoryOwner::open(selection.cwd)?;
    let streams = Streams::open(selection.input,
        selection.read_grant.map(|path| (directory.current.as_str(), path)))?;
    let decoder = ElfDecoder::parse(&image, Architecture::Aarch64).ok()?;
    let plan = decoder
        .bounded_static_plan(
            USER_START..USER_END,
            STACK_START..STACK_TOP,
            MAX_IMAGE_BYTES,
        )
        .ok()?;
    for segment in plan.segments() {
        let segment = segment.ok()?;
        if segment.pages.start < HEAP_END && HEAP_BASE < segment.pages.end {
            return None;
        }
    }
    // Preserve the actual PMM measurement net of any page-aligned committed
    // kernel-heap growth. The registry owns root, frame, streams and cwd.
    let before = pool.available_memory();
    let heap_before = crate::allocator::heap_stats().total_bytes;
    let mut space = unsafe { UserAddressSpace::load_static(pool, hhdm, &plan)? };
    let args = [canonical.as_bytes()];
    let stack = initial_stack::plan(
        plan.stack(),
        StackAbi::Aarch64,
        StackImage {
            entry: plan.entry(),
            phent: decoder.header().phentsize,
            phnum: decoder.header().phnum,
            mapped_phdr: plan.program_headers().mapped_address,
            header_bytes: plan.program_headers().bytes,
            interpreter_base: None,
        },
        &args,
        &[] as &[&[u8]],
        StackRandom::EarlyStaticNoLibc,
    )
    .ok()?;
    let regs = stack
        .write_to(
            &mut space,
            |space, range| {
                for p in ((range.start & !(PAGE_SIZE - 1))..range.end).step_by(PAGE_SIZE) {
                    if space.page(p).map(|p| p.1) != Some(UserAccess::ReadWrite) {
                        return Err(());
                    }
                }
                Ok(())
            },
            |space, a, b| space.copy_to_user(a, b).ok_or(()),
        )
        .ok()?;
    if space.page(GUARD_START).is_some() {
        return None;
    }
    let frame = ExceptionFrame::new_user(
        plan.entry(),
        regs.rsp,
        [
            regs.argc as u64,
            regs.argv as u64,
            regs.envp as u64,
            0,
            0,
            0,
        ],
    );
    let app = RegisteredApp {
        space,
        frame,
        streams,
        directory,
        arena: Arena {
            next: HEAP_BASE,
            mappings: 0,
        },
        volume: fsck_volume,
    };

    Some(LoadedApp {
        app,
        canonical,
        image_bytes: image.len(),
        argc: regs.argc,
        before,
        heap_before,
    })
}

fn run_selected<'a>(
    session: &mut vectors::SwitchSession<RegisteredApp<'a>>,
    selection: Selection<'_>,
    fsck_volume: Option<&'static [u8]>,
    pool: &'a PhysicalMemoryManager,
    kernel: &Mmu<'_>,
    hhdm: usize,
    uart: &mut impl Write,
) -> Option<TaskIdentity> {
    let diagnostic = selection.diagnostic;
    let open_before = vfs::get_vfs()?.open_file_count();
    let handles_before = vfs::root_memfs_stats().open_handles;
    let LoadedApp {
        app,
        canonical,
        image_bytes,
        argc,
        before,
        heap_before,
    } = load_app(selection, fsck_volume, pool, hhdm)?;
    let root = app.space.root();

    let mut reads = 0;
    let mut writes = 0;
    let mut unsupported = 0;
    let mut cwd_reads = 0;
    let mut cwd_changes = 0;
    let mut pid_reads = 0;
    let mut diagnostic_clock_reads = 0;
    let mut diagnostic_clock_bounds = None;
    let mut absent_system_stats = 0;
    let mut absent_framebuffer = 0;
    let mut fsck_report = None;
    let mut fsck_calls = 0;
    let mut exit = None;
    // Scope closes admissions first on failure; watchdog retires before
    // outer session drops actual registered resources. No app can exist
    // as a runnable context without the registry and its identity.
    let mut execution = session.scope();
    let id = execution.prepare(app)?;
    // The existing libdunit GetPid wrapper is u32. Do not silently truncate
    // a kernel identity even though private bootstrap admissions are finite.
    u32::try_from(id.raw()).ok()?;
    if execution.ready(id) || execution.returned_identity().is_some() {
        return None;
    }
    execution.publish_prepared(id)?;
    writeln!(
        uart,
        "[ARM-APP-OWNER] prepared id={} TTBR0={:#x} image={}",
        id.raw(),
        root,
        canonical
    )
    .ok()?;

    let job_start=crate::clock::monotonic_ns();
    let overall=crate::clock::Deadline::at(job_start.checked_add(MAX_JOB_NS)?);
    let mut entries=0u32;
    let mut longest_entry_ns=0u64;
    let mut sleeps = registered_sleep::SleepState::new();
    let mut deadlines = registered_deadline::DeadlineState::new();
    let mut waits = registered_wait_set::WaitSetState::new();
    let mut polls = registered_poll::PollState::new();
    for _ in 0..MAX_TRAPS {
        if overall.expired(){
            writeln!(uart,"[ARM-APP-FAIL] overall job deadline reached").ok()?;
            return None;
        }
        if !execution.resources(id)?.valid_context(root) {
            return None;
        }
        let Some((trap,watchdog))=(unsafe {
            vectors::run_el0_switch_with_entry(&mut execution,id,kernel.root(),||Watchdog::arm_entry(overall))
        }) else {
            if overall.expired(){
                writeln!(uart,"[ARM-APP-FAIL] overall job deadline reached before entry").ok()?;
            }
            return None;
        };
        let returned_ns=crate::clock::monotonic_ns();
        entries=entries.checked_add(1)?;
        longest_entry_ns=longest_entry_ns.max(returned_ns.checked_sub(watchdog.started_ns)?);
        let actual=execution.returned_identity()?;
        if actual!=id{return None;}
        let app=execution.returned_resources_mut(actual)?;
        let RegisteredApp {space,frame,streams,directory,arena,volume}=app;
        if trap==TrapKind::Irq {
            let observed=watchdog.consume_irq(frame)?;
            let started=watchdog.started_ns;
            let due=watchdog.due_ns;
            drop(watchdog);
            writeln!(uart,"[ARM-APP-FAIL] bounded watchdog caught: actual IRQ id={} start={} due={} observed={} elapsed_ns={}",id.raw(),started,due,observed,observed.checked_sub(started)?).ok()?;
            return None;
        }
        // Every actual SVC stops/clears the entry timer before any user
        // copy, VFS operation, mapping, capture or UART work. A pending
        // masked compare cannot become a stale next-entry timeout.
        drop(watchdog);
        if overall.expired(){
            writeln!(uart,"[ARM-APP-FAIL] overall job deadline reached after entry").ok()?;
            return None;
        }
        if trap!=TrapKind::Sync{return None;}
        let site = CallSite::arm_svc(frame.esr, frame.spsr, frame.elr, frame.sp_el0, &frame.x)?;
        if space.page(site.instruction_pc as usize)?.1 != UserAccess::ReadExecute {
            return None;
        }
        let args = site.call.args();
        if matches!(site.call.decode(), Some(Syscall::Sleep | Syscall::WaitSetWait | Syscall::Poll)) {
            let outcome = match site.call.decode() {
                Some(Syscall::Sleep) => sleeps.run(&mut deadlines, &mut execution, actual, root, args[0], overall, uart)?,
                Some(Syscall::WaitSetWait) => waits.run(&mut deadlines, &mut execution, actual, root, args, overall, uart)?,
                Some(Syscall::Poll) => polls.run(&mut deadlines, &mut execution, actual, root, args, overall, uart)?,
                _ => unreachable!(),
            };
            match outcome {
                registered_deadline::DispatchOutcome::Immediate(result) => {
                    execution.returned_resources_mut(actual)?.frame.set_result_bits(result as u64);
                    execution.publish_ready(actual)?;
                }
                // The exact blocked record has already received checked
                // result/copy and become Ready on a real IRQ.
                registered_deadline::DispatchOutcome::Woken => {},
            }
            continue;
        }
        let result = match site.call.decode() {
            Some(Syscall::Exit) => {
                exit = Some(args[0] as i32);
                break;
            }
            Some(Syscall::GetPid) => {
                // Read the selected returned record's actual identity. It
                // remains stable across SVCs, and cannot name another task.
                pid_reads += 1;
                i64::from(u32::try_from(actual.raw()).ok()?)
            }
            Some(Syscall::ClockGetTime) => {
                // Use the returned record's actual address-space owner and
                // the same native clock service as ordinary x86 dispatch.
                // No scheduler, UTC fallback, PID lookup or stats authority.
                let diagnostic_start = diagnostic.then(crate::clock::monotonic_ns);
                let result = crate::native_services::clock_gettime(
                    args[0], args[1], checked_range,
                    |address, bytes| space.copy_to_user(address as usize, bytes).ok_or(EFAULT),
                );
                if let Some(start) = diagnostic_start.filter(|_| args[0] == 1 && result == 0) {
                    diagnostic_clock_reads += 1;
                    diagnostic_clock_bounds = Some((start, crate::clock::monotonic_ns()));
                }
                result
            }
            // These are exact existing ENOSYS results. The diagnostic
            // witness counts them separately from unexpected unsupported
            // calls; it does not authorize or publish a partial report.
            Some(Syscall::GetSystemStats) if diagnostic => {
                absent_system_stats += 1;
                crate::native_system_stats::report(None, |_| Err(ENOSYS))
            }
            Some(Syscall::GetFramebuffer) if diagnostic => {
                absent_framebuffer += 1;
                ENOSYS
            }
            Some(Syscall::Read) => {
                reads += 1;
                stream_read(space, streams, args)
            }
            Some(Syscall::Write) => {
                writes += 1;
                stream_write(space, streams, args)
            }
            Some(Syscall::GetCwd) => {
                let result = directory.current.report(args[1] as usize, |bytes| {
                    space.copy_to_user(args[0] as usize, bytes).ok_or(EFAULT)
                });
                if result >= 0 {
                    cwd_reads += 1;
                }
                result
            }
            Some(Syscall::Chdir) if directory.scope.is_some() => {
                let result = directory.chdir(space, args);
                if result == 0 {
                    cwd_changes += 1;
                }
                result
            }
            Some(Syscall::Open) if streams.file_grant.is_some() => {
                scoped_open(space, streams, directory.current.as_str(), args)
            }
            Some(Syscall::Close) if streams.file_grant.is_some() => {
                streams.close_granted(args[0]).map(|_| 0).unwrap_or_else(|e| e)
            }
            Some(Syscall::Dup) if streams.file_grant.is_some() => {
                streams.dup_granted(args[0], args[1]).unwrap_or_else(|e| e)
            }
            Some(Syscall::Fcntl) if streams.file_grant.is_some() => {
                streams.fcntl_granted(args[0], args[1], args[2]).unwrap_or_else(|e| e)
            }
            Some(Syscall::Stat) if streams.file_grant.is_some() => {
                scoped_stat(space, streams, directory.current.as_str(), args)
            }
            Some(Syscall::Fstat) if streams.file_grant.is_some() => scoped_fstat(space, streams, args),
            Some(Syscall::Seek) if streams.file_grant.is_some() => scoped_seek(streams, args),
            Some(Syscall::Mmap) => MmapRequest::validate(
                args[0] as usize,
                args[1] as usize,
                args[2] as u32,
                args[3] as u32,
            )
            .and_then(|r| arena.map(space, r))
            .unwrap_or_else(|e| e),
            Some(Syscall::Fsck) if volume.is_some() => {
                let request = FsckRequest::validate(args[0], |address, count| {
                    let span = UserBounds::new(USER_START)
                        .span(address as usize, count)
                        .ok_or(EFAULT)?;
                    if span
                        .pages()
                        .any(|page| space.page(page).map(|p| p.1) != Some(UserAccess::ReadWrite))
                    {
                        return Err(EFAULT);
                    }
                    Ok(())
                });
                match request.and_then(|request| {
                    request.report(
                        || {
                            crate::fs::dunitfs::check_partition_snapshot(volume.unwrap())
                                .map_err(native_fsck::checker_errno)
                        },
                        |address, bytes| space.copy_to_user(address as usize, bytes).ok_or(EFAULT),
                    )
                }) {
                    Ok(report) => {
                        fsck_calls += 1;
                        fsck_report = Some(report);
                        0
                    }
                    Err(error) => error,
                }
            }
            _ => {
                unsupported += 1;
                ENOSYS
            }
        };
        frame.set_result_bits(result as u64);
        execution.publish_ready(actual)?;
    }

    let Some(code)=exit else{
        writeln!(uart,"[ARM-APP-FAIL] bounded trap budget exhausted entries={}",entries).ok()?;
        return None;
    };
    let job_elapsed=crate::clock::monotonic_ns().checked_sub(job_start)?;
    execution.close_selected(id, code)?;
    if execution.exit_snapshot(id).is_some()
        || execution.consume_exit(id).is_some()
        || execution.returned_identity().is_some()
    {
        return None;
    }
    // Capture and explicitly close the real owned descriptor table while
    // the exact selected task is Dead but still fenced. The resource
    // stays in its registry until registry-owned actual destruction.
    let app = execution.retiring_resources_mut(id)?;
    let (out, err) = app.capture_and_close()?;
    let grant_stats = app.streams.grant_stats;
    let mappings = app.arena.mappings;
    let mapped_bytes = app.arena.next - HEAP_BASE;
    let volume_size = app.volume.map(|bytes| bytes.len());
    if app.directory.scope.is_some() {
        writeln!(uart,"[ARM-APP-CWD] actual directory owner: gets={} changes={} final={}; scoped metadata only, no Process",
            cwd_reads,cwd_changes,app.directory.current.as_str()).ok()?;
    }
    let report = execution.finish_retirement(id)?;
    if report.id != id
        || report.code != code
        || report.lifecycle.returns != report.lifecycle.resumes.checked_add(1)?
        || report.lifecycle.returns!=entries
    {
        return None;
    }
    let after = pool.available_memory();
    let heap_after = crate::allocator::heap_stats().total_bytes;
    let growth = heap_after
        .checked_sub(heap_before)
        .and_then(|bytes| usize::try_from(bytes).ok());
    if growth
        .filter(|bytes| bytes % PAGE_SIZE == 0)
        .and_then(|bytes| before.checked_sub(bytes))
        != Some(after)
    {
        writeln!(uart,"[ARM-APP-FAIL] PMM actual root cleanup before={} after={} heap_before={} heap_after={}",before,after,heap_before,heap_after).ok()?;
        return None;
    }
    if vfs::get_vfs()?.open_file_count() != open_before
        || vfs::root_memfs_stats().open_handles != handles_before
    {
        return None;
    }
    if execution.exit_snapshot(id) != Some(report)
        || execution.consume_exit(id) != Some(report)
        || execution.consume_exit(id).is_some()
        || execution.resources(id).is_some()
        || !execution.retired()
    {
        return None;
    }

    writeln!(
        uart,
        "[ARM-APP-PMM] root frames reclaimed; committed heap growth={} bytes",
        growth?
    )
    .ok()?;
    writeln!(uart,"[ARM-APP-FD] common descriptor table: 3 authentic slot bindings retired; stale identities rejected; no Process").ok()?;
    if let Some(stats) = grant_stats {
        writeln!(uart, "[ARM-APP-GRANT] actual file opens={} explicit closes={} reclaimed={} reused={}; pinned backend anchor retired, no global FD authority",
            stats.opened, stats.closed, stats.reclaimed, stats.reused).ok()?;
        if stats.duplicated != 0 || stats.self_dups != 0 {
            writeln!(uart, "[ARM-APP-GRANT-DUP] local alias bindings={} dup2 replaced={} self no-ops={}; shared descriptions and stale bindings retired",
                stats.duplicated, stats.replaced, stats.self_dups).ok()?;
        }
    }
    sleeps.report(id, uart)?;
    waits.report(id, uart)?;
    polls.report(id, uart)?;
    writeln!(uart,"[ARM-APP-TIMER] entries={} max_entry_observed_ns={} job_elapsed_ns={} entry_budget_ns={} job_budget_ns={}",
        entries,longest_entry_ns,job_elapsed,Watchdog::ENTRY_LIMIT_NS,MAX_JOB_NS).ok()?;
    writeln!(uart,"[ARM-APP-OWNER] retired id={} Exit({}) getpid_calls={}; actual root/frame/streams/cwd retired, one-shot result",id.raw(),code,pid_reads).ok()?;
    print_capture(uart, "stdout", &out)?;
    print_capture(uart, "stderr", &err)?;
    let verified_workload = if diagnostic {
        volume_size.is_none() && code == 0 && reads == 0 && !out.is_empty() && err.is_empty()
            && absent_system_stats == 1 && absent_framebuffer == 1
            && diagnostic_clock_reads == 1 && pid_reads == 1 && cwd_reads == 1
    } else if let Some(report) = fsck_report {
        volume_size.is_some() && fsck_calls == 1 && code == report.verdict.code() as i32
    } else {
        volume_size.is_none() && code == 0 && reads != 0
    };
    if !verified_workload || unsupported != 0 || mappings == 0 || writes == 0 {
        writeln!(uart,"[ARM-APP-FAIL] incomplete runtime behavior: Exit({}) unsupported={} maps={} reads={} writes={}",code,unsupported,mappings,reads,writes).ok()?;
        return None;
    }
    if let Some(report) = fsck_report {
        writeln!(uart,"[Green Tea] ARM private read-only Fsck: volume_bytes={} verdict={} generation={} nodes={}/{} corrupt={} bitmap_errors={}; actual report delivered; no mounted disk or writes",
            volume_size?,report.verdict.code(),report.generation,report.nodes_ok,report.nodes_total,report.nodes_corrupt,report.bitmap_errors).ok()?;
    }
    if diagnostic {
        let (start, end) = diagnostic_clock_bounds?;
        if end < start { return None; }
        writeln!(uart,"[ARM-APP-DIAGNOSTIC-CLOCK] before_ns={} after_ns={}",start,end).ok()?;
        writeln!(uart,"[Green Tea] ARM private VFS diagnostic: image={} bytes={} argc={} mapped_heap={} bytes={} reads={} writes={} stats_ENOSYS={} framebuffer_ENOSYS={} monotonic={} pid={} cwd={} unexpected={} Exit({}); actual root and streams reclaimed; returns={} resumes={}",
            canonical,image_bytes,argc,mappings,mapped_bytes,reads,writes,absent_system_stats,absent_framebuffer,diagnostic_clock_reads,pid_reads,cwd_reads,unsupported,code,report.lifecycle.returns,report.lifecycle.resumes).ok()?;
    } else {
        writeln!(uart,"[Green Tea] ARM private VFS static application: image={} bytes={} argc={} mapped_heap={} bytes={} reads={} writes={} unsupported={} Exit({}); actual root and streams reclaimed; returns={} resumes={}",
            canonical,image_bytes,argc,mappings,mapped_bytes,reads,writes,unsupported,code,report.lifecycle.returns,report.lifecycle.resumes).ok()?;
    }
    Some(id)
}

/// Failure has no successful exit report. Audit the actual resource
/// baseline only after the registry/session is destroyed, including all
/// streams, path grants, user roots and native frames.
struct AbortBaseline{
    free:usize,
    heap:u64,
    opens:usize,
    handles:u64,
}
impl AbortBaseline{
    fn capture(pool:&PhysicalMemoryManager)->Option<Self>{
        if crate::clock::arm_wait::active() { return None; }
        Some(Self {free:pool.available_memory(),heap:crate::allocator::heap_stats().total_bytes,
            opens:vfs::get_vfs()?.open_file_count(),handles:vfs::root_memfs_stats().open_handles})
    }
    fn verify(self,pool:&PhysicalMemoryManager,uart:&mut impl Write)->Option<()>{
        let growth=crate::allocator::heap_stats().total_bytes.checked_sub(self.heap).and_then(|b|usize::try_from(b).ok())?;
        if growth%PAGE_SIZE!=0 || self.free.checked_sub(growth)!=Some(pool.available_memory())
            || crate::clock::arm_wait::active()
            || vfs::get_vfs()?.open_file_count()!=self.opens || vfs::root_memfs_stats().open_handles!=self.handles{
            writeln!(uart,"[ARM-APP-FAIL] abort ownership baseline mismatch").ok()?;
            return None;
        }
        writeln!(uart,"[ARM-APP-ABORT] actual registry root/frame/streams/cwd/grants reclaimed; committed heap growth={} bytes; no exit result",growth).ok()
    }
}

/// Missing private selector = no application admission. Any invalid or
/// ambiguous selector/extent fails the opt-in qualification closed.
pub(super) fn run(
    entries: &[&Entry],
    pool: &PhysicalMemoryManager,
    kernel: &Mmu<'_>,
    hhdm: usize,
    uart: &mut impl Write,
) -> Option<()> {
    let selector =
        archive_handoff::probe_module(b"dunit-private-static-app", entries, hhdm, |va, pa, len| {
            mmu::translated(va, pa, len, Probe::El1Read)
        })
        .ok()?;
    // A real immutable partition snapshot is an explicit additional grant,
    // carried by checked external module bytes. Never lookup any mounted disk.
    let volume = archive_handoff::probe_module(
        b"dunit-private-fsck-volume",
        entries,
        hhdm,
        |va, pa, len| mmu::translated(va, pa, len, Probe::El1Read),
    )
    .ok()?;
    // Optional second trusted selector is a private finite peer job,
    // never an ambient spawn API. It uses the same registry after the
    // first actual owner is consumed and may reuse physical/storage slots.
    let peer = archive_handoff::probe_module(
        b"dunit-private-static-app-peer",
        entries,
        hhdm,
        |va, pa, len| mmu::translated(va, pa, len, Probe::El1Read),
    )
    .ok()?;
    let child = archive_handoff::probe_module(
        b"dunit-private-static-app-child",
        entries,
        hhdm,
        |va, pa, len| mmu::translated(va, pa, len, Probe::El1Read),
    )
    .ok()?;
    let Some(selector) = selector else {
        return (volume.is_none() && peer.is_none() && child.is_none()).then_some(());
    };
    if (peer.is_some() || child.is_some()) && volume.is_some() || peer.is_some() && child.is_some()
    {
        return None;
    }
    let selection = selected_paths(selector)?;
    if selection.diagnostic && (volume.is_some() || peer.is_some() || child.is_some()) {
        return None;
    }
    if let Some(child) = child {
        let child_selection = selected_paths(child)?;
        // This distinct parent/child proof admits only its existing stream
        // authority, not V3 file grants or implicit grant inheritance.
        if selection.read_grant.is_some() || child_selection.read_grant.is_some() || child_selection.diagnostic {
            return None;
        }
        return wait_app_smoke::run(selection, child_selection, pool, kernel, hhdm, uart);
    }
    let peer = match peer {
        Some(bytes) => {
            let selection = selected_paths(bytes)?;
            if selection.diagnostic { return None; }
            Some(selection)
        }
        None => None,
    };
    let mut session=vectors::SwitchSession::acquire()?;
    let baseline=AbortBaseline::capture(pool)?;
    let Some(first)=run_selected(&mut session,selection,volume,pool,kernel,hhdm,uart) else{
        drop(session);
        baseline.verify(pool,uart)?;
        return None;
    };
    if let Some(peer)=peer{
        let baseline=AbortBaseline::capture(pool)?;
        let Some(second)=run_selected(&mut session,peer,None,pool,kernel,hhdm,uart) else{
            drop(session);
            baseline.verify(pool,uart)?;
            return None;
        };
        if second.raw() <= first.raw() {
            return None;
        }
        writeln!(uart,"[ARM-APP-PEER] same registry retired independently: first={} second={}, distinct kernel identities",first.raw(),second.raw()).ok()?;
    }
    Some(())
}

#[path = "wait_app_smoke.rs"]
mod wait_app_smoke;

#[path = "registered_sleep.rs"]
mod registered_sleep;

#[path = "registered_deadline.rs"]
mod registered_deadline;

#[path = "registered_wait_set.rs"]
mod registered_wait_set;

#[path = "registered_readiness.rs"]
mod registered_readiness;

#[path = "registered_poll.rs"]
mod registered_poll;
