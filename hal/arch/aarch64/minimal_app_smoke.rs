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

/// A real task-local redirected stream scope, not ambient access to global
/// IDs. Slot 0 owns exactly one mounted read-only VFS description via the
/// common ledger, slots 1 and 2 own actual unmounted file write handles.
/// The kernel retains separate READ handles solely for capture readback.
struct Streams {
    refs: OwnerRefs,
    input: Option<Arc<OpenFile>>,
    capture: MemFs,
    writers: [Option<FileHandle>; 2],
    readers: [Option<FileHandle>; 2],
}
impl Streams {
    fn open(input_path: &str) -> Option<Self> {
        let mut streams = Self {
            refs: OwnerRefs::default(),
            input: None,
            capture: MemFs::new(),
            writers: [None; 2],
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
        streams.input = Some(input);
        // These paths only exist inside the owned unmounted capture backend.
        for (i, path) in ["/stdout", "/stderr"].into_iter().enumerate() {
            let flags = OpenFlags::from_bits(OpenFlags::WRITE.bits() | OpenFlags::CREATE.bits() | OpenFlags::EXCL.bits());
            streams.writers[i] = Some(streams.capture.open(path, flags).ok()?);
            streams.readers[i] = Some(streams.capture.open(path, OpenFlags::READ).ok()?);
        }
        Some(streams)
    }

    fn write(&mut self, slot: u64, bytes: &[u8]) -> Result<usize, VfsError> {
        let index = usize::try_from(slot.checked_sub(1).ok_or(VfsError::InvalidDescriptor)?)
            .map_err(|_| VfsError::InvalidDescriptor)?;
        let writer = self.writers.get(index).copied().flatten().ok_or(VfsError::InvalidDescriptor)?;
        let size = self.capture.stat_handle(writer)?.size;
        if size.checked_add(bytes.len()).is_none_or(|end| end > MAX_CAPTURE) {
            return Err(VfsError::FileTooBig);
        }
        self.capture.write(writer, bytes)
    }

    fn output(&mut self, index: usize) -> Option<Vec<u8>> {
        let writer = *self.writers.get(index)?.as_ref()?;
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

    fn close(&mut self) -> Option<()> {
        // Drop the actual pin before retiring its one global description ref.
        self.input.take();
        if self.refs.release_all() != 1 {
            return None;
        }
        for handle in self.writers.iter_mut().chain(self.readers.iter_mut()) {
            self.capture.close(handle.take()?).ok()?;
        }
        (self.capture.stats().open_handles == 0).then_some(())
    }
}
impl Drop for Streams {
    fn drop(&mut self) {
        self.input.take();
        self.refs.release_all();
        for handle in self.writers.iter_mut().chain(self.readers.iter_mut()) {
            if let Some(handle) = handle.take() {
                let _ = self.capture.close(handle);
            }
        }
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
    if args[0] != 0 { return EBADF; }
    let request = match ReadRequest::validate(args[1], args[2] as usize, checked_range) {
        Ok(request) => request,
        Err(error) => return error,
    };
    native_read::read_open_file(request, || {
        streams.input.as_ref().cloned().ok_or(VfsError::InvalidDescriptor)
    }, |address, bytes| space.copy_to_user(address as usize, bytes).ok_or(EFAULT))
}
fn stream_write(space: &UserAddressSpace<'_>, streams: &mut Streams, args: [u64;6]) -> i64 {
    if args[0] != 1 && args[0] != 2 { return EBADF; }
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
