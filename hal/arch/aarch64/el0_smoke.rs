//! Private external ARM64 ELF execution fixtures. This is deliberately not
//! the native OS syscall dispatcher or a task-admission policy layer.
use super::{
    archive_handoff,
    early_irq::Watchdog,
    mmu::{self, Mmu, Probe, UserAccess},
    user_space::{
        UserAddressSpace, GUARD_START, MAX_IMAGE_BYTES, STACK_START, STACK_TOP, USER_END,
        USER_START,
    },
};
use crate::task_context::UserControlContext;
use crate::{
    arch::vectors::{self, ExceptionFrame, TrapKind},
    elf_decoder::{Architecture, ElfDecoder},
    fs::{
        memfs::MemFs,
        vfs::{self, FileDescriptor, FileHandle, FileSystem, OpenFile, OpenFlags, VfsError},
    },
    initial_stack::{self, StackAbi, StackImage, StackRandom},
    native_call::{
        numbers::{Syscall, EACCES, EBADF, EFAULT, EINVAL, ENOMEM, ENOSYS, EOPNOTSUPP},
        CallSite,
    },
    native_read::{self, ReadRequest},
    native_file_meta::{self, StatRequest},
    native_services,
    native_system_stats,
    native_write::{self, WriteRequest},
    pmm_pool::PhysicalMemoryManager,
    user_vm::UserBounds,
};
use alloc::{sync::Arc, vec::Vec};
use core::fmt::Write;
use limine::memory_map::Entry;

// This fixture consumes the same native syscall decoding/errno definitions
// as x86 production. Decoding an ID does not implement the service.
#[path = "system_stats_smoke.rs"]
mod system_stats_smoke;

const EXPECTED_ARGS: [u64; 6] = [
    0x1122334455667788,
    0x2233445566778899,
    0x33445566778899aa,
    0x445566778899aabb,
    0x5566778899aabbcc,
    0x66778899aabbccdd,
];
#[derive(Clone, Copy)]
enum Expected {
    Svc,
    Fault,
    Timeout,
    Stack,
    Clock,
    SystemFacts,
    Read,
    Write,
    FileMeta,
}

/// Private probe authority: an actual open VFS description created by the
/// trusted kernel from the sole data entry in the supplied test archive.
/// The guest receives this exact descriptor number as an identifier, not
/// permission to index the global VFS namespace.
struct ProbeReadGrant {
    fd: FileDescriptor,
    file: Arc<OpenFile>,
}
impl ProbeReadGrant {
    fn open() -> Option<Self> {
        let archive = crate::initrd::get_initrd()?;
        let [entry] = archive.entries() else {
            return None;
        };
        let fd = vfs::open_path("/", &entry.name, OpenFlags::READ).ok()?;
        let file = match vfs::pin_file(fd) {
            Ok(file) => file,
            Err(_) => {
                let _ = vfs::close_fd(fd);
                return None;
            }
        };
        Some(Self { fd, file })
    }
}
impl Drop for ProbeReadGrant {
    fn drop(&mut self) {
        let _ = vfs::close_fd(self.fd);
    }
}

/// Private writable test authority. This filesystem is new, unmounted and
/// exclusively owned by the fixture. The mounted VFS remains read-only on
/// ARM. Use two genuine backend handles to the same file, one WRITE-only and
/// one READ-only; do not counterfeit Process/FD or grant ambient paths.
struct ProbeWriteGrant {
    fs: MemFs,
    writer: Option<FileHandle>,
    reader: Option<FileHandle>,
    // Expected committed bytes are copied from the guest's successful actual
    // write requests, not preset file contents. The test readback must match.
    expected: [u8; 64],
    used: usize,
}
impl ProbeWriteGrant {
    fn new() -> Option<Self> {
        const NAME: &str = "/private-write-capture";
        let mut fs = MemFs::new();
        let flags = OpenFlags::from_bits(
            OpenFlags::WRITE.bits() | OpenFlags::CREATE.bits() | OpenFlags::EXCL.bits(),
        );
        let writer = fs.open(NAME, flags).ok()?;
        let reader = match fs.open(NAME, OpenFlags::READ) {
            Ok(reader) => reader,
            Err(_) => {
                let _ = fs.close(writer);
                return None;
            }
        };
        Some(Self {
            fs,
            writer: Some(writer),
            reader: Some(reader),
            expected: [0; 64],
            used: 0,
        })
    }
    fn contains(&self, handle: FileHandle) -> bool {
        self.writer == Some(handle) || self.reader == Some(handle)
    }
    fn write(&mut self, handle: FileHandle, bytes: &[u8]) -> Result<usize, VfsError> {
        if !self.contains(handle) {
            return Err(VfsError::InvalidDescriptor);
        }
        let is_writer = self.writer == Some(handle);
        // Keep this test's private capture small, independently from the
        // real shared 64 KiB input bound.
        if is_writer && bytes.len() > self.expected.len() - self.used {
            return Err(VfsError::FileTooBig);
        }
        let n = self.fs.write(handle, bytes)?;
        if is_writer {
            if n > bytes.len() {
                return Err(VfsError::IoError);
            }
            self.expected[self.used..self.used + n].copy_from_slice(&bytes[..n]);
            self.used += n;
        }
        Ok(n)
    }
    fn verify_and_close(&mut self) -> Option<()> {
        let w = self.writer?;
        let r = self.reader?;
        // Three successful writes totaling 18 bytes. None of the rejected
        // pointers, unauthorized handles, or readonly writes may alter the
        // file, either cursor, or the successful byte sequence.
        if self.used != 18
            || self.fs.stat_handle(w).ok()?.size != self.used
            || self.fs.seek(w, 0, 1).ok()? != self.used as u64
            || self.fs.seek(r, 0, 1).ok()? != 0
        {
            return None;
        }
        let mut readback = [0u8; 64];
        if self.fs.read(r, &mut readback).ok()? != self.used
            || readback[..self.used] != self.expected[..self.used]
            || self.fs.read(r, &mut readback[..1]).ok()? != 0
        {
            return None;
        }
        self.fs.close(w).ok()?;
        self.writer = None;
        self.fs.close(r).ok()?;
        self.reader = None;
        (self.fs.stats().open_handles == 0).then_some(())
    }
}
impl Drop for ProbeWriteGrant {
    fn drop(&mut self) {
        if let Some(w) = self.writer.take() {
            let _ = self.fs.close(w);
        }
        if let Some(r) = self.reader.take() {
            let _ = self.fs.close(r);
        }
    }
}

fn trial(
    data: &[u8],
    expected: Expected,
    pool: &PhysicalMemoryManager,
    kernel: &Mmu<'_>,
    hhdm: usize,
    uart: &mut impl Write,
) -> Option<()> {
    // Declare the exclusive owner before all backing, so failure drops
    // real resources before the final cleanup fence is released.
    let mut lifecycle = vectors::PrivateExecution::acquire()?;
    if matches!(expected, Expected::SystemFacts) {
        system_stats_smoke::run(pool, uart)?;
    }
    let before = pool.available_memory();
    let read_grant = if matches!(expected, Expected::Read | Expected::FileMeta) {
        let open_before = vfs::get_vfs()?.open_file_count();
        let handles_before = vfs::root_memfs_stats().open_handles;
        Some((ProbeReadGrant::open()?, open_before, handles_before))
    } else {
        None
    };
    let mut write_grant = if matches!(expected, Expected::Write) {
        let before = vfs::root_memfs_stats();
        let namespace_before = vfs::get_vfs()?.open_file_count();
        Some((ProbeWriteGrant::new()?, before, namespace_before))
    } else {
        None
    };
    let decoder = ElfDecoder::parse(data, Architecture::Aarch64).ok()?;
    let plan = decoder
        .bounded_static_plan(
            USER_START..USER_END,
            STACK_START..STACK_TOP,
            MAX_IMAGE_BYTES,
        )
        .ok()?;
    let mut space = unsafe { UserAddressSpace::load_static(pool, hhdm, &plan)? };
    if space.page(plan.entry())?.1 != UserAccess::ReadExecute
        || space.page(STACK_TOP - 1)?.1 != UserAccess::ReadWrite
        || space.page(GUARD_START).is_some()
        || space.page(super::early_uart::VA).is_some()
    {
        return None;
    }
    let mut frame = if matches!(expected, Expected::Stack) {
        let args = [b"el0-stack".as_slice(), b"alpha", b""];
        let env = [b"DUNIT_PROOF=stack".as_slice()];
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
            &env,
            StackRandom::EarlyStaticNoLibc,
        )
        .ok()?;
        let regs = stack
            .write_to(
                &mut space,
                |space, range| {
                    // All stack pages are verified before the first byte is copied.
                    // This entire user root is detached and will be destroyed on
                    // any write/preflight failure.
                    for page in ((range.start & !4095)..range.end).step_by(4096) {
                        if space.page(page).map(|p| p.1) != Some(UserAccess::ReadWrite) {
                            return Err(());
                        }
                    }
                    Ok(())
                },
                |space, address, bytes| space.copy_to_user(address, bytes).ok_or(()),
            )
            .ok()?;
        ExceptionFrame::new_user(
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
        )
    } else if let Some((grant, _, _)) = &write_grant {
        ExceptionFrame::new_user(
            plan.entry(),
            STACK_TOP,
            [grant.writer? as u64, grant.reader? as u64, 0, 0, 0, 0],
        )
    } else if let Some((grant, _, _)) = &read_grant {
        ExceptionFrame::new_user(plan.entry(), STACK_TOP, [grant.fd as u64, 0, 0, 0, 0, 0])
    } else {
        ExceptionFrame::new_user(plan.entry(), STACK_TOP, [0; 6])
    };
    let watchdog = Watchdog::arm()?;
    // This scope closes admission before backing destructors on every exit.
    let mut execution = lifecycle.scope();
    let mut unknown = false;
    let mut unsupported = false;
    let mut done = false;
    let mut clock_results = [0u8; 4];
    let mut unavailable_stats = 0u8;
    let mut read_results = [0u8; 4];
    let mut write_results = [0u8; 5];
    let mut stat_results = [0u8; 3];
    let mut seek_results = [0u8; 3];
    // New private service fixtures have larger bounded trap sequences.
    // Preserve the original four-trap limit for all older fixtures.
    let max_traps = match expected {
        Expected::Clock | Expected::SystemFacts => 10,
        Expected::Read | Expected::Write => 11,
        Expected::FileMeta => 24,
        _ => 4,
    };
    for _ in 0..max_traps {
        if space.page(frame.elr as usize)?.1 != UserAccess::ReadExecute
            || space.page((frame.sp_el0 as usize).checked_sub(1)?)?.1 != UserAccess::ReadWrite
        {
            return None;
        }
        // The previous Returned ticket is released only here, after the
        // actual trap handler chose a valid continuation.
        let trap = unsafe { vectors::run_el0_owned(&mut execution, &mut frame, space.root(), kernel.root())? };
        match trap {
            TrapKind::Irq => {
                watchdog.consume_irq(&mut frame)?;
                if !matches!(expected, Expected::Timeout) {
                    return None;
                }
                writeln!(
                    uart,
                    "[Green Tea] ARM EL0 watchdog IRQ caught; kernel root restored"
                )
                .ok()?;
                done = true;
                break;
            }
            TrapKind::Sync => {
                let ec = (frame.esr >> 26) & 0x3f;
                if frame.spsr & 0xf != 0 {
                    return None;
                }
                if let Some(site) =
                    CallSite::arm_svc(frame.esr, frame.spsr, frame.elr, frame.sp_el0, &frame.x)
                {
                    if space.page(site.instruction_pc as usize)?.1 != UserAccess::ReadExecute {
                        return None;
                    }
                    let call = site.call;
                    let args = call.args();
                    let decoded = call.decode();
                    if matches!(expected, Expected::Write) {
                        let (grant, _, _) = write_grant.as_mut()?;
                        if decoded == Some(Syscall::Write) {
                            let handle = usize::try_from(args[0]).ok()?;
                            let result = if !grant.contains(handle) {
                                EBADF
                            } else {
                                match WriteRequest::from_user(
                                    args[1],
                                    usize::try_from(args[2]).ok()?,
                                    |address, count| {
                                        let address =
                                            usize::try_from(address).map_err(|_| EFAULT)?;
                                        // Fallible complete owned buffer before copy.
                                        let mut bytes = Vec::new();
                                        bytes.try_reserve_exact(count).map_err(|_| ENOMEM)?;
                                        bytes.resize(count, 0);
                                        space.copy_from_user(address, &mut bytes).ok_or(EFAULT)?;
                                        Ok(bytes)
                                    },
                                ) {
                                    Ok(request) => native_write::write_owned(&request, |bytes| {
                                        grant.write(handle, bytes)
                                    }),
                                    Err(error) => error,
                                }
                            };
                            let bucket = match result {
                                0..=i64::MAX => 0,
                                EBADF => 1,
                                EACCES => 2,
                                EINVAL => 3,
                                EFAULT => 4,
                                _ => return None,
                            };
                            write_results[bucket] += 1;
                            frame.set_result_bits(result as u64);
                            continue;
                        }
                        if decoded == Some(Syscall::Exit)
                            && args[0] == 46
                            && write_results == [4, 1, 1, 1, 2]
                        {
                            grant.verify_and_close()?;
                            writeln!(uart, "[Green Tea] ARM EL0 shared Write: unmounted MemFS actual committed bytes/cursor, EBADF/EACCES/EINVAL/EFAULT and no partial mutation Exit(46)").ok()?;
                            done = true;
                            break;
                        }
                        return None;
                    }
                    if matches!(expected, Expected::Read | Expected::FileMeta) {
                        let (grant, _, _) = read_grant.as_ref()?;
                        if matches!(expected, Expected::FileMeta) {
                            if decoded == Some(Syscall::Fstat) {
                                let result = if args[0] != grant.fd as u64 {
                                    EBADF
                                } else {
                                    match StatRequest::validate(args[1], |address, count| {
                                        let address = usize::try_from(address).map_err(|_| EFAULT)?;
                                        UserBounds::new(USER_START).span(address, count)
                                            .map(|_| ()).ok_or(EFAULT)
                                    }) {
                                        Ok(request) => request.report(|| grant.file.stat(), |address, bytes| {
                                            let address = usize::try_from(address).map_err(|_| EFAULT)?;
                                            space.copy_to_user(address, bytes).ok_or(EFAULT)
                                        }),
                                        Err(error) => error,
                                    }
                                };
                                let bucket = match result {
                                    0 => 0,
                                    EBADF => 1,
                                    EFAULT => 2,
                                    _ => return None,
                                };
                                stat_results[bucket] += 1;
                                frame.set_result_bits(result as u64);
                                continue;
                            }
                            if decoded == Some(Syscall::Seek) {
                                let result = if args[0] != grant.fd as u64 {
                                    EBADF
                                } else {
                                    native_file_meta::seek_open_file(args[1] as i64, args[2] as u32, || Ok(grant.file.clone()))
                                };
                                let bucket = match result {
                                    0..=i64::MAX => 0,
                                    EBADF => 1,
                                    EINVAL => 2,
                                    _ => return None,
                                };
                                seek_results[bucket] += 1;
                                frame.set_result_bits(result as u64);
                                continue;
                            }
                            if decoded == Some(Syscall::Exit) && args[0] == 47
                                && stat_results == [2,1,4] && seek_results == [5,1,3]
                                && read_results == [3,0,0,0]
                                && grant.file.seek(0,1).ok()? == 3
                                && grant.file.stat().ok()?.size == 64
                            {
                                writeln!(uart, "[Green Tea] ARM EL0 shared Seek/Fstat: one owned VFS description, signed SET/CUR/END, cursor and EOF, real stat ABI bytes, EBADF/EINVAL/four EFAULT and no partial copy Exit(47)").ok()?;
                                done = true;
                                break;
                            }
                        }
                        if decoded == Some(Syscall::Read) {
                            let result = if args[0] != grant.fd as u64 {
                                EBADF
                            } else {
                                match ReadRequest::validate(
                                    args[1],
                                    usize::try_from(args[2]).ok()?,
                                    |address, len| {
                                        let address =
                                            usize::try_from(address).map_err(|_| EFAULT)?;
                                        UserBounds::new(USER_START)
                                            .span(address, len)
                                            .map(|_| ())
                                            .ok_or(EFAULT)
                                    },
                                ) {
                                    Ok(request) => native_read::read_open_file(
                                        request,
                                        || Ok(grant.file.clone()),
                                        |address, bytes| {
                                            let address =
                                                usize::try_from(address).map_err(|_| EFAULT)?;
                                            space.copy_to_user(address, bytes).ok_or(EFAULT)
                                        },
                                    ),
                                    Err(error) => error,
                                }
                            };
                            let bucket = match result {
                                0..=i64::MAX => 0,
                                EBADF => 1,
                                EINVAL => 2,
                                EFAULT => 3,
                                _ => return None,
                            };
                            read_results[bucket] += 1;
                            frame.set_result_bits(result as u64);
                            continue;
                        }
                        if matches!(expected, Expected::Read)
                            && decoded == Some(Syscall::Exit)
                            && args[0] == 45
                            && read_results == [5, 1, 1, 2]
                        {
                            writeln!(uart, "[Green Tea] ARM EL0 shared VFS Read: actual open description, owned grant, cursor/EOF/short read, EBADF/EINVAL/EFAULT and no partial copy Exit(45)").ok()?;
                            done = true;
                            break;
                        }
                        return None;
                    }
                    if matches!(expected, Expected::Clock | Expected::SystemFacts) {
                        if matches!(expected, Expected::SystemFacts)
                            && decoded == Some(Syscall::GetSystemStats)
                        {
                            // Only the common resource subset and a private
                            // task registry exist. The full fixed wire cannot
                            // be populated. Real common refusal must not copy.
                            let result = native_system_stats::report(None, |bytes| {
                                space.copy_to_user(args[0] as usize, bytes).ok_or(EFAULT)
                            });
                            if result != ENOSYS { return None; }
                            unavailable_stats = unavailable_stats.checked_add(1)?;
                            frame.set_result_bits(result as u64);
                            continue;
                        }
                        if decoded == Some(Syscall::ClockGetTime) {
                            // This is an owned, detached user root; use real
                            // shared ClockGetTime and checked user RAM copy,
                            // not a fabricated Process or fixture output.
                            let result = native_services::clock_gettime(
                                args[0],
                                args[1],
                                |address, len| {
                                    let address = usize::try_from(address).map_err(|_| EFAULT)?;
                                    UserBounds::new(USER_START)
                                        .span(address, len)
                                        .map(|_| ())
                                        .ok_or(EFAULT)
                                },
                                |address, bytes| {
                                    let address = usize::try_from(address).map_err(|_| EFAULT)?;
                                    space.copy_to_user(address, bytes).ok_or(EFAULT)
                                },
                            );
                            let bucket = match result {
                                0 => 0,
                                EINVAL => 1,
                                EOPNOTSUPP => 2,
                                EFAULT => 3,
                                _ => return None,
                            };
                            clock_results[bucket] += 1;
                            frame.set_result_bits(result as u64);
                            continue;
                        }
                        if matches!(expected, Expected::SystemFacts)
                            && decoded == Some(Syscall::Exit) && args[0] == 58
                            && unavailable_stats == 2 && clock_results == [2, 1, 1, 1]
                        {
                            writeln!(uart, "[Green Tea] ARM EL0 native system facts: incomplete SystemStats ENOSYS twice, no partial wire; real monotonic progress; EINVAL/UTC EOPNOTSUPP/EFAULT Exit(58)").ok()?;
                            done = true;
                            break;
                        }
                        if matches!(expected, Expected::Clock)
                            && decoded == Some(Syscall::Exit)
                            && args[0] == 44
                            && clock_results == [2, 1, 1, 4]
                        {
                            writeln!(uart, "[Green Tea] ARM EL0 shared ClockGetTime: monotonic progress; EINVAL, UTC EOPNOTSUPP, four EFAULT; guest readback and no partial copy Exit(44)").ok()?;
                            done = true;
                            break;
                        }
                        return None;
                    }
                    if matches!(expected, Expected::Stack)
                        && decoded == Some(Syscall::Exit)
                        && args[0] == 43
                    {
                        writeln!(uart, "[Green Tea] ARM EL0 initial stack: libdunit argc/argv/envp/auxv/PHDR readback Exit(43); AAPCS64 SP aligned").ok()?;
                        done = true;
                        break;
                    }
                    if matches!(expected, Expected::Svc) {
                        if !unknown
                            && decoded.is_none()
                            && call.number() == u64::MAX
                            && args == EXPECTED_ARGS
                        {
                            // Only x0 changes. The immutable call envelope
                            // retains original x0..x5 and ELR continuation.
                            frame.set_result_bits(ENOSYS as u64);
                            unknown = true;
                            writeln!(
                                uart,
                                "[Green Tea] ARM EL0 SVC #0: x8={:#x} six args exact; ENOSYS",
                                call.number()
                            )
                            .ok()?;
                            continue;
                        }
                        if unknown
                            && !unsupported
                            && decoded == Some(Syscall::AbiQuery)
                            && args == [0; 6]
                        {
                            // Even a manifest-defined service is not present
                            // in this private bootstrap. Never fake ABI support.
                            frame.set_result_bits(ENOSYS as u64);
                            unsupported = true;
                            writeln!(
                                uart,
                                "[Green Tea] ARM EL0 defined AbiQuery remains unsupported: ENOSYS"
                            )
                            .ok()?;
                            continue;
                        }
                        if unknown && decoded == Some(Syscall::Exit) && args[0] == 42 {
                            writeln!(
                                uart,
                                "[Green Tea] ARM EL0 Exit(42) captured; preserved SVC continuation"
                            )
                            .ok()?;
                            done = true;
                            break;
                        }
                    }
                    // Known but unimplemented services must never succeed
                    // in the private fixture. No general ARM dispatch yet.
                    return None;
                }
                // The independent fault program tries the low, privileged
                // UART address. A lower-EL read translation fault must return
                // to the kernel, never access the mapping in its boot root.
                let fsc = frame.esr & 0x3f;
                if matches!(expected, Expected::Fault)
                    && ec == 0x24
                    && (4..=7).contains(&fsc)
                    && frame.esr & ((1 << 10) | (1 << 6)) == 0
                    && frame.far == super::early_uart::VA as u64
                {
                    writeln!(
                        uart,
                        "[Green Tea] ARM EL0 protected device fault contained: ESR={:#x} FAR={:#x}",
                        frame.esr, frame.far
                    )
                    .ok()?;
                    done = true;
                    break;
                }
                let _ = writeln!(
                    uart,
                    "[ARM-EL0-FAIL] sync ESR={:#x} FAR={:#x} x8={:#x} x0={:#x} ELR={:#x}",
                    frame.esr, frame.far, frame.x[8], frame.x[0], frame.elr
                );
                return None;
            }
            _ => return None,
        }
    }
    // Close admission, but retain the Returned hardware pin and common
    // finalization fence until every actual fixture resource is retired.
    drop(execution);
    // Both watchdog MMIO and PMM teardown execute only after run_el0
    // returned through the exact boot-root continuation.
    drop(watchdog);
    drop(space);
    if let Some((grant, open_before, handles_before)) = read_grant {
        drop(grant);
        if vfs::get_vfs()?.open_file_count() != open_before
            || vfs::root_memfs_stats().open_handles != handles_before
        {
            return None;
        }
        writeln!(
            uart,
            "{}",
            if matches!(expected, Expected::FileMeta) {
                "[Green Tea] ARM EL0 shared Seek/Fstat: open descriptor and backing handle reclaimed"
            } else {
                "[Green Tea] ARM EL0 shared VFS Read: open descriptor and backing handle reclaimed"
            }
        ).ok()?;
    }
    if let Some((grant, before, namespace_before)) = write_grant {
        drop(grant);
        let after = vfs::root_memfs_stats();
        if (
            before.files,
            before.directories,
            before.bytes,
            before.open_handles,
        ) != (
            after.files,
            after.directories,
            after.bytes,
            after.open_handles,
        ) || vfs::get_vfs()?.open_file_count() != namespace_before
        {
            return None;
        }
        writeln!(
            uart,
            "[Green Tea] ARM EL0 shared Write: private handles closed; mounted root unchanged"
        )
        .ok()?;
    }
    if !done || pool.available_memory() != before {
        return None;
    }
    let report = lifecycle.finish_cleanup()?;
    if report.returns == 0 || report.resumes.checked_add(1)? != report.returns {
        return None;
    }
    writeln!(uart, "[Green Tea] ARM EL0 common lifecycle: returns={} resumes={}; Ready/Running/Dead/Reaped, cleanup fence retired; no scheduler", report.returns, report.resumes).ok()?;
    Some(())
}
pub(super) fn run(
    entries: &[&Entry],
    pool: &PhysicalMemoryManager,
    kernel: &Mmu<'_>,
    hhdm: usize,
    uart: &mut impl Write,
) -> Option<()> {
    let get = |label: &[u8]| {
        archive_handoff::probe_module(label, entries, hhdm, |va, pa, len| {
            mmu::translated(va, pa, len, Probe::El1Read)
        })
        .ok()
        .flatten()
    };
    let svc = get(b"dunit-el0-probe")?;
    let fault = get(b"dunit-el0-fault")?;
    let timeout = get(b"dunit-el0-timeout")?;
    // An invalid optional module is an error, even if it is not selected
    // until later. Each item retains the checked external module extent.
    let optional = |label: &[u8]| {
        archive_handoff::probe_module(label, entries, hhdm, |va, pa, len| {
            mmu::translated(va, pa, len, Probe::El1Read)
        })
        .ok()
    };
    let stack = optional(b"dunit-el0-stack")?;
    let clock = optional(b"dunit-el0-clock")?;
    let system_facts = optional(b"dunit-el0-system-facts")?;
    let read = optional(b"dunit-el0-read")?;
    let write = optional(b"dunit-el0-write")?;
    let file_meta = optional(b"dunit-el0-file-meta")?;
    let jobs = [
        Some((svc, Expected::Svc)),
        Some((fault, Expected::Fault)),
        Some((timeout, Expected::Timeout)),
        stack.map(|data| (data, Expected::Stack)),
        clock.map(|data| (data, Expected::Clock)),
        system_facts.map(|data| (data, Expected::SystemFacts)),
        read.map(|data| (data, Expected::Read)),
        write.map(|data| (data, Expected::Write)),
        file_meta.map(|data| (data, Expected::FileMeta)),
        Some((svc, Expected::Svc)),
    ];

    // Opt-in qualification only: real checked external fixtures use the
    // same runnable observation queue as x86 before their actual HAL entry.
    // They are not Processes, and there is no scheduling, wake or migration
    // policy here. All are ready in FIFO order on the single boot owner;
    // no fabricated wake/locality boost is assigned to these jobs.
    use crate::runnable_queue::{ReadyPreference, RunnableQueue};
    let mut queue = RunnableQueue::new();
    queue.try_reserve_limit(jobs.len())?;
    for (id, job) in jobs.iter().enumerate() {
        if job.is_some() {
            queue.try_enqueue_bounded(id, ReadyPreference::default(), jobs.len())?;
        }
    }
    let count = queue.len();
    // Refresh a real pending fixture before admission. A stale selection
    // must not remove or authorize its newly published identity.
    let stale = queue.candidate_at(0)?;
    let fresh = queue.try_enqueue_bounded(stale.id, ReadyPreference::default(), jobs.len())?;
    if stale == fresh
        || queue.contains(stale)
        || queue.remove_candidate(stale)
        || !queue.contains(fresh)
        || queue.len() != count
    {
        return None;
    }
    let mut completed = 0;
    let mut previous = None;
    while let Some(candidate) = queue.next_candidate(0, None) {
        if completed >= count
            || previous.is_some_and(|id| id >= candidate.id)
            || !queue.contains(candidate)
            || !queue.remove_candidate(candidate)
            || queue.contains(candidate)
        {
            return None;
        }
        let (data, expected) = *jobs.get(candidate.id)?.as_ref()?;
        // trial validates the address space and actual native frame, then
        // vectors::run_el0 uses the existing CPU-bound Admission ticket.
        // Removal of the observation itself grants no execution authority.
        trial(data, expected, pool, kernel, hhdm, uart)?;
        completed += 1;
        previous = Some(candidate.id);
    }
    if completed != count || queue.len() != 0 {
        return None;
    }
    writeln!(uart, "[Green Tea] ARM EL0 common runnable queue: {} external fixtures; FIFO, stale generation rejected, retired; no scheduler", completed).ok()?;
    writeln!(
        uart,
        "[Green Tea] ARM EL0 fixture proof: SVC/resume/fault/timeout/reentry/reclaim; no scheduler"
    )
    .ok()
}
