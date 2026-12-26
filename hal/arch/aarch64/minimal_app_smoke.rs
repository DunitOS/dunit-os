//! Opt-in native static application admission from the real read-only VFS.
//! No Process, PID, scheduler, ambient stdout, or general syscall policy.
//! Trusted fixture metadata selects paths; the kernel contains no app names.
use super::{
    archive_handoff,
    early_irq::Watchdog,
    mmu::{self, Mmu, Probe, UserAccess},
    user_space::{UserAddressSpace, GUARD_START, MAX_IMAGE_BYTES, STACK_START, STACK_TOP, USER_END, USER_START},
};
use crate::{
    arch::vectors::{self, ExceptionFrame, TrapKind},
    descriptor_slots::{DescriptorBinding, DescriptorSlots},
    elf_decoder::{Architecture, ElfDecoder},
    fs::{memfs::MemFs, owner_refs::OwnerRefs, vfs::{self, FileHandle, FileSystem, OpenFile, OpenFlags, VfsError}},
    initial_stack::{self, StackAbi, StackImage, StackRandom},
    native_call::{numbers::{Syscall, EBADF, EFAULT, EINVAL, ENOMEM, ENOSYS}, CallSite},
    native_mmap::MmapRequest,
    native_fsck::{self, FsckRequest},
    native_read::{self, ReadRequest},
    native_write::{self, WriteRequest},
    pmm_pool::PhysicalMemoryManager,
    task_context::UserControlContext,
    user_vm::{UserBounds, PAGE_SIZE, USER_MMAP_BASE},
};
use alloc::{sync::Arc, vec::Vec};
use core::fmt::Write;
use limine::memory_map::Entry;

const MAX_SELECTOR: usize = 512;
const MAX_CAPTURE: usize = 16 * 1024;
const MAX_TRAPS: usize = 128;
// Same lower anonymous base as the x86 mapper; the private profile bounds
// its eager automatic allocator to a smaller, separately checked arena.
const HEAP_BASE: usize = USER_MMAP_BASE;
const HEAP_END: usize = HEAP_BASE + 8 * 1024 * 1024;

fn selected_paths(bytes: &[u8]) -> Option<(&str, &str)> {
    if bytes.len() > MAX_SELECTOR || bytes.contains(&0) {
        return None;
    }
    let text = core::str::from_utf8(bytes).ok()?;
    let mut lines = text.lines();
    if lines.next()? != "DUNIT-PRIVATE-STATIC-APP-1" {
        return None;
    }
    let image = lines.next()?;
    let input = lines.next()?;
    if lines.next().is_some() || ![image, input].iter().all(|p| {
        p.starts_with('/') && p.len() <= crate::exec_limits::MAX_ITEM_BYTES
            && p.bytes().all(|b| b.is_ascii_graphic())
    }) {
        return None;
    }
    Some((image, input))
}

/// Actual target authorities remain task-local. Numeric slot bindings and
/// their generations use the same common table as x86 Process.
enum ScopedTarget {
    Input(Arc<OpenFile>),
    Output(FileHandle),
}
struct ScopedFd {
    identity: u64,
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
    all_closed: bool,
}

/// The table owns the actual input pin and two unmounted write handles.
/// The OwnerRefs ledger still owns one global VFS reference, not per-slot
/// grants. Separate private READ handles are only for capture readback.
struct Streams {
    slots: DescriptorSlots<ScopedFd>,
    refs: OwnerRefs,
    capture: MemFs,
    readers: [Option<FileHandle>; 2],
}
impl Streams {
    fn open(input_path: &str) -> Option<Self> {
        let mut streams = Self {
            slots: DescriptorSlots::new(),
            refs: OwnerRefs::default(),
            capture: MemFs::new(),
            readers: [None; 2],
        };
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
            identity: 0, target: ScopedTarget::Input(input),
        }).is_none());
        // These paths only exist inside the owned unmounted capture backend.
        for (i, path) in ["/stdout", "/stderr"].into_iter().enumerate() {
            let flags = OpenFlags::from_bits(OpenFlags::WRITE.bits() | OpenFlags::CREATE.bits() | OpenFlags::EXCL.bits());
            let slot = streams.slots.first_free(0).ok()?;
            if slot.number() != i as u32 + 1 { return None; }
            let writer = streams.capture.open(path, flags).ok()?;
            assert!(streams.slots.install(slot, ScopedFd {
                identity: 0, target: ScopedTarget::Output(writer),
            }).is_none());
            streams.readers[i] = Some(streams.capture.open(path, OpenFlags::READ).ok()?);
        }
        Some(streams)
    }

    fn input(&self, raw: u64) -> Option<&Arc<OpenFile>> {
        match &self.slots.get(&u32::try_from(raw).ok()?)?.target {
            ScopedTarget::Input(file) => Some(file),
            ScopedTarget::Output(_) => None,
        }
    }

    fn writer(&self, raw: u64) -> Option<FileHandle> {
        match &self.slots.get(&u32::try_from(raw).ok()?)?.target {
            ScopedTarget::Output(writer) => Some(*writer),
            ScopedTarget::Input(_) => None,
        }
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
                ScopedTarget::Output(handle) => {
                    retired.all_closed &= self.capture.close(handle).is_ok();
                    retired.writers += 1;
                }
            }
        }
        // Every actual input pin is gone before closing the ledger ref.
        retired.refs = self.refs.release_all();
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
        // Prove the exact actual three bound descriptions, then their
        // invalidation. Numeric slot reuse cannot make a captured generation
        // valid; this runtime uses the same lookup primitive as x86 waits.
        let observed = [
            self.slots.get(&0)?.binding(),
            self.slots.get(&1)?.binding(),
            self.slots.get(&2)?.binding(),
        ];
        if self.slots.len() != 3 || observed.contains(&0)
            || observed[0] == observed[1] || observed[0] == observed[2] || observed[1] == observed[2]
            || observed.iter().enumerate().any(|(slot, &id)| self.slots.get_matching(slot as u32, id).is_none())
            || self.input(0).is_none() || self.writer(1).is_none() || self.writer(2).is_none()
        {
            return None;
        }
        let retired = self.retire_all();
        (retired.all_closed && retired.input_pins == 1 && retired.writers == 2
            && retired.readers == 2 && retired.refs == 1 && self.slots.len() == 0
            && observed.iter().enumerate().all(|(slot, &id)| self.slots.get_matching(slot as u32, id).is_none()))
            .then_some(())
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

fn run_selected(
    image_path: &str, input_path: &str, fsck_volume: Option<&[u8]>, pool: &PhysicalMemoryManager,
    kernel: &Mmu<'_>, hhdm: usize, uart: &mut impl Write,
) -> Option<()> {
    // Must outlive ALL address-space/stream/vector resources, including
    // failures. TrialScope is declared after those resources.
    let mut lifecycle = vectors::PrivateExecution::acquire()?;
    let open_before = vfs::get_vfs()?.open_file_count();
    let handles_before = vfs::root_memfs_stats().open_handles;
    let (canonical, image) = vfs::read_exec_image("/", image_path, MAX_IMAGE_BYTES).ok()?;
    let mut streams = Streams::open(input_path)?;
    let decoder = ElfDecoder::parse(&image, Architecture::Aarch64).ok()?;
    let plan = decoder.bounded_static_plan(USER_START..USER_END, STACK_START..STACK_TOP, MAX_IMAGE_BYTES).ok()?;
    for segment in plan.segments() {
        let segment = segment.ok()?;
        if segment.pages.start < HEAP_END && HEAP_BASE < segment.pages.end {
            return None;
        }
    }
    // Snapshot allocation and stream setup are kernel heap ownership.
    // The single-BSP probe may grow the shared kernel heap while running.
    // Committed heap backing stays in the allocator for reuse; measure
    // private address-space reclamation net of that exact page-aligned growth.
    let before = pool.available_memory();
    let heap_before = crate::allocator::heap_stats().total_bytes;
    let mut space = unsafe { UserAddressSpace::load_static(pool, hhdm, &plan)? };
    let args = [canonical.as_bytes()];
    let stack = initial_stack::plan(
        plan.stack(), StackAbi::Aarch64,
        StackImage {
            entry: plan.entry(),
            phent: decoder.header().phentsize,
            phnum: decoder.header().phnum,
            mapped_phdr: plan.program_headers().mapped_address,
            header_bytes: plan.program_headers().bytes,
            interpreter_base: None,
        },
        &args, &[] as &[&[u8]], StackRandom::EarlyStaticNoLibc,
    ).ok()?;
    let regs = stack.write_to(&mut space, |space, range| {
        for p in ((range.start & !(PAGE_SIZE-1))..range.end).step_by(PAGE_SIZE) {
            if space.page(p).map(|p| p.1) != Some(UserAccess::ReadWrite) { return Err(()); }
        }
        Ok(())
    }, |space,a,b| space.copy_to_user(a,b).ok_or(())).ok()?;
    if space.page(GUARD_START).is_some() { return None; }
    let mut frame = ExceptionFrame::new_user(plan.entry(), regs.rsp,
        [regs.argc as u64, regs.argv as u64, regs.envp as u64, 0,0,0]);
    let mut arena = Arena { next: HEAP_BASE, mappings: 0 };
    let mut reads = 0;
    let mut writes = 0;
    let mut unsupported = 0;
    let mut fsck_report = None;
    let mut fsck_calls = 0;
    let mut exit = None;
    let watchdog = Watchdog::arm()?;
    let mut execution = lifecycle.scope();
    for _ in 0..MAX_TRAPS {
        if space.page(frame.elr as usize)?.1 != UserAccess::ReadExecute
            || space.page((frame.sp_el0 as usize).checked_sub(1)?)?.1 != UserAccess::ReadWrite
        { return None; }
        let trap = unsafe { vectors::run_el0_owned(&mut execution, &mut frame, space.root(), kernel.root())? };
        if trap == TrapKind::Irq {
            watchdog.consume_irq(&mut frame)?;
            writeln!(uart,"[ARM-APP-FAIL] bounded watchdog caught").ok()?;
            return None;
        }
        if trap != TrapKind::Sync { return None; }
        let site = CallSite::arm_svc(frame.esr, frame.spsr, frame.elr, frame.sp_el0, &frame.x)?;
        if space.page(site.instruction_pc as usize)?.1 != UserAccess::ReadExecute { return None; }
        let args = site.call.args();
        let result = match site.call.decode() {
            Some(Syscall::Exit) => { exit = Some(args[0] as i32); break; }
            Some(Syscall::Read) => { reads += 1; stream_read(&mut space, &streams, args) }
            Some(Syscall::Write) => { writes += 1; stream_write(&space, &mut streams, args) }
            Some(Syscall::Mmap) => MmapRequest::validate(args[0] as usize,args[1] as usize,args[2] as u32,args[3] as u32)
                .and_then(|r| arena.map(&mut space,r)).unwrap_or_else(|e| e),
            Some(Syscall::Fsck) if fsck_volume.is_some() => {
                let request = FsckRequest::validate(args[0], |address, count| {
                    let span = UserBounds::new(USER_START).span(address as usize, count).ok_or(EFAULT)?;
                    if span.pages().any(|page| space.page(page).map(|p| p.1) != Some(UserAccess::ReadWrite)) {
                        return Err(EFAULT);
                    }
                    Ok(())
                });
                match request.and_then(|request| request.report(
                    || crate::fs::dunitfs::check_partition_snapshot(fsck_volume.unwrap())
                        .map_err(native_fsck::checker_errno),
                    |address, bytes| space.copy_to_user(address as usize, bytes).ok_or(EFAULT),
                )) {
                    Ok(report) => {
                        fsck_calls += 1;
                        fsck_report = Some(report);
                        0
                    }
                    Err(error) => error,
                }
            }
            _ => { unsupported += 1; ENOSYS }
        };
        frame.set_result_bits(result as u64);
    }
    // Actual output on success or error; the harness matches the captured
    // bytes, not a kernel-generated fake app transcript.
    drop(execution);
    drop(watchdog);
    drop(space);
    let after = pool.available_memory();
    let heap_after = crate::allocator::heap_stats().total_bytes;
    let growth = heap_after.checked_sub(heap_before).and_then(|bytes| usize::try_from(bytes).ok());
    if growth.filter(|bytes| bytes % PAGE_SIZE == 0)
        .and_then(|bytes| before.checked_sub(bytes)) != Some(after)
    {
        writeln!(uart,"[ARM-APP-FAIL] PMM actual root cleanup before={} after={} heap_before={} heap_after={}",before,after,heap_before,heap_after).ok()?;
        return None;
    }
    writeln!(uart,"[ARM-APP-PMM] root frames reclaimed; committed heap growth={} bytes",growth?).ok()?;
    let out = streams.output(0)?;
    let err = streams.output(1)?;
    streams.close()?;
    drop(streams);
    writeln!(uart,"[ARM-APP-FD] common descriptor table: 3 authentic slot bindings retired; stale identities rejected; no Process").ok()?;

    if vfs::get_vfs()?.open_file_count() != open_before
        || vfs::root_memfs_stats().open_handles != handles_before
    { return None; }
    let report = lifecycle.finish_cleanup()?;
    if report.returns != report.resumes + 1 { return None; }
    let code = exit?;
    print_capture(uart,"stdout",&out)?;
    print_capture(uart,"stderr",&err)?;
    // A selected read-only diagnostics job may legitimately return degraded
    // or unrecoverable; require its actual delivered report to agree with exit.
    // The usual static program still needs actual stdin and a normal exit.
    let verified_workload = if let Some(report) = fsck_report {
        fsck_volume.is_some() && fsck_calls == 1 && code == report.verdict.code() as i32
    } else {
        fsck_volume.is_none() && code == 0 && reads != 0
    };
    if !verified_workload || unsupported != 0 || arena.mappings == 0 || writes == 0 {
        writeln!(uart,"[ARM-APP-FAIL] incomplete runtime behavior: Exit({}) unsupported={} maps={} reads={} writes={}",code,unsupported,arena.mappings,reads,writes).ok()?;
        return None;
    }
    if let Some(report) = fsck_report {
        writeln!(uart,"[Green Tea] ARM private read-only Fsck: volume_bytes={} verdict={} generation={} nodes={}/{} corrupt={} bitmap_errors={}; actual report delivered; no mounted disk or writes",
            fsck_volume?.len(), report.verdict.code(), report.generation, report.nodes_ok, report.nodes_total, report.nodes_corrupt, report.bitmap_errors).ok()?;
    }
    writeln!(uart,"[Green Tea] ARM private VFS static application: image={} bytes={} argc={} mapped_heap={} bytes={} reads={} writes={} unsupported={} Exit({}); actual root and streams reclaimed; returns={} resumes={}",
        canonical,image.len(),regs.argc,arena.mappings,arena.next-HEAP_BASE,reads,writes,unsupported,code,report.returns,report.resumes).ok()?;
    // Only the opt-in qualification caller can select the workload. Its
    // actual successful runtime behavior is checked independently in the
    // external proof, not by an app-name/expected-output match in kernel.
    Some(())
}

/// Missing private selector = no application admission. Any invalid or
/// ambiguous selector/extent fails the opt-in qualification closed.
pub(super) fn run(
    entries: &[&Entry], pool: &PhysicalMemoryManager, kernel: &Mmu<'_>, hhdm: usize,
    uart: &mut impl Write,
) -> Option<()> {
    let selector = archive_handoff::probe_module(b"dunit-private-static-app", entries, hhdm, |va,pa,len| {
        mmu::translated(va,pa,len,Probe::El1Read)
    }).ok()?;
    // A real immutable partition snapshot is an explicit additional grant,
    // carried by checked external module bytes. Never lookup any mounted disk.
    let volume = archive_handoff::probe_module(b"dunit-private-fsck-volume", entries, hhdm, |va,pa,len| {
        mmu::translated(va,pa,len,Probe::El1Read)
    }).ok()?;
    let Some(selector) = selector else { return volume.is_none().then_some(()); };
    let (image,input) = selected_paths(selector)?;
    run_selected(image,input,volume,pool,kernel,hhdm,uart)
}
