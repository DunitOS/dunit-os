use alloc::string::String;
use alloc::vec::Vec;

mod exec;
pub(crate) use exec::{prepare_exec, PreparedExec};
use crate::exec_limits::{MAX_ITEMS as EXEC_ARGS_MAX, MAX_ITEM_BYTES as EXEC_STRING_MAX};
mod interpreter;
mod parser;
pub use parser::*;
use interpreter::{read_installed_interpreter, installed_interpreter_path, MAX_INTERP_BYTES};

use crate::memory::pmm::PhysicalAddress;
use crate::memory::vmm::{AddressSpace, PageFlags, VirtualAddress};
use crate::process::{Process, ProcessId};

pub const USER_STACK_SIZE: usize = 0x10000;
pub const USER_STACK_TOP: usize = 0x00007FFF_FFFFF000;


// SysV auxiliary-vector types the initial stack carries (static-first subset).
const AT_PHDR: u64 = 3;
const AT_PHENT: u64 = 4;
const AT_PHNUM: u64 = 5;
const AT_PAGESZ: u64 = 6;
const AT_BASE: u64 = 7;
const AT_ENTRY: u64 = 9;
const AT_SECURE: u64 = 23;
const AT_RANDOM: u64 = 25;

fn align_down(value: usize, align: usize) -> usize {
    value & !(align - 1)
}

/// Prepare argv, env and TLS. The caller publishes the task after committing
/// its foreground or descriptor state.
pub fn prepare_process_elf_env_suspended(
    pid: ProcessId,
    data: &[u8],
    argv: &[String],
    extra_env: &[&str],
) -> Result<(), ElfError> {
    prepare_process_elf_env_impl(pid, data, argv, extra_env)
}
/// Complete static-only execution plan for a boot session. It cannot resolve
/// a dynamic interpreter through the pre-publication archive namespace.
pub(crate) struct StaticProcessImage<'a> {
    parser: ElfParser<'a>,
    plan: ImageLoadPlan<'a>,
}

impl<'a> StaticProcessImage<'a> {
    pub(crate) fn validate(data: &'a [u8], max_mapped: usize) -> Result<Self, ElfError> {
        let parser = ElfParser::new(data)?;
        let plan = parser.bounded_boot_plan(PAGE_SIZE..USER_STACK_TOP - USER_STACK_SIZE, max_mapped)?;
        Ok(Self { parser, plan })
    }

    pub(crate) fn prepare(self, pid: ProcessId, argv: &[String]) -> Result<(), ElfError> {
        prepare_process_image(pid, &self.parser, &self.plan, None, argv, &[])
    }
}

const MAX_INTERP_PATH: usize = 256;
const PIE_MAIN_BIAS: usize = 0x40_0000;
const INTERPRETER_BIAS: usize = 0x2000_0000;

fn valid_interpreter_path(path: &str) -> bool {
    path.starts_with('/')
        && path.len() <= MAX_INTERP_PATH
        && path.bytes().all(|b| b.is_ascii_graphic())
        && !path.split('/').skip(1).any(|part| part.is_empty() || part == "." || part == "..")
}

fn interpreter_path_allowed(path: &str) -> bool {
    if crate::hal::installed_root_mode() == crate::hal::InstalledRootMode::SessionV1 {
        installed_interpreter_path(path)
    } else {
        valid_interpreter_path(path)
    }
}

fn read_vfs_interpreter(path: &str) -> Result<Vec<u8>, ElfError> {
    if crate::hal::installed_root_mode() == crate::hal::InstalledRootMode::SessionV1 {
        return read_installed_interpreter(path, crate::fs::vfs::pin_installed_system);
    }
    if !valid_interpreter_path(path) {
        return Err(ElfError::UnsupportedDynamicLinking);
    }
    let file = crate::fs::vfs::open_kernel_file("/", path)
        .map_err(|_| ElfError::UnsupportedDynamicLinking)?;
    let stat = file.stat().map_err(|_| ElfError::UnsupportedDynamicLinking)?;
    if stat.file_type != crate::fs::vfs::FileType::File || stat.size > MAX_INTERP_BYTES {
        return Err(ElfError::UnsupportedDynamicLinking);
    }
    let mut data = Vec::with_capacity(stat.size);
    let mut buf = [0u8; 4096];
    loop {
        let count = file.read(&mut buf).map_err(|_| ElfError::UnsupportedDynamicLinking)?;
        if count == 0 {
            return Ok(data);
        }
        if data.len().saturating_add(count) > MAX_INTERP_BYTES {
            return Err(ElfError::UnsupportedDynamicLinking);
        }
        data.extend_from_slice(&buf[..count]);
    }
}

/// Validate a static executable or a `PT_INTERP`-linked executable before spawning.
pub fn validate_executable(data: &[u8]) -> Result<(), ElfError> {
    let parser = ElfParser::parse_image(data)?;
    let (dynamic, interp) = parser.linker_requirement()?;
    match interp {
        Some(path) => {
            if !interpreter_path_allowed(path) {
                return Err(ElfError::UnsupportedDynamicLinking);
            }
            let main_bias = if parser.header().elf_type == ELF_TYPE_DYN {
                PIE_MAIN_BIAS
            } else {
                0
            };
            let _ = parser.load_plan(main_bias, PAGE_SIZE..USER_STACK_TOP - USER_STACK_SIZE)?;
            Ok(())
        }
        None if dynamic => Err(ElfError::UnsupportedDynamicLinking),
        None => {
            let main_bias = if parser.header().elf_type == ELF_TYPE_DYN {
                PIE_MAIN_BIAS
            } else {
                0
            };
            let _ = parser.load_plan(main_bias, PAGE_SIZE..USER_STACK_TOP - USER_STACK_SIZE)?;
            Ok(())
        }
    }
}

fn prepare_process_elf_env_impl(
    pid: ProcessId,
    data: &[u8],
    argv: &[String],
    extra_env: &[&str],
) -> Result<(), ElfError> {
    let parser = ElfParser::parse_image(data)?;
    let (dynamic, interp) = parser.linker_requirement()?;
    let main_bias = if parser.header().elf_type == ELF_TYPE_DYN {
        PIE_MAIN_BIAS
    } else {
        0
    };
    if let Some(interp_path) = interp {
        let interp_data = read_vfs_interpreter(interp_path)?;
        let (main, interpreter) = parser.interpreted_load_plan(
            interp_path,
            &interp_data,
            main_bias,
            INTERPRETER_BIAS,
            PAGE_SIZE..USER_STACK_TOP - USER_STACK_SIZE,
        )?;
        prepare_process_image(pid, &parser, &main, Some(&interpreter), argv, extra_env)
    } else if dynamic {
        Err(ElfError::UnsupportedDynamicLinking)
    } else {
        let plan = parser.load_plan(main_bias, PAGE_SIZE..USER_STACK_TOP - USER_STACK_SIZE)?;
        prepare_process_image(pid, &parser, &plan, None, argv, extra_env)
    }
}

fn prepare_process_image(
    pid: ProcessId,
    parser: &ElfParser<'_>,
    main: &ImageLoadPlan<'_>,
    interpreter: Option<&InterpreterLoadPlan<'_>>,
    argv: &[String],
    env: &[&str],
) -> Result<(), ElfError> {
    let prepared = crate::process::with_process_mut(pid, |process| {
        if load_into_process_address_space(main, interpreter, process).is_err() {
            crate::memory::serial_write("[ELF-TEST] process load failed\r\n");
            return Err(crate::process::ProcessError::InvalidUserContext);
        }

        if interpreter.is_none() && install_initial_tls(parser, process).is_err() {
            crate::memory::serial_write("[ELF-TEST] TLS image setup failed\r\n");
            return Err(crate::process::ProcessError::InvalidUserContext);
        }

        let initial_stack = match process.address_space().ok_or(ElfError::InvalidProgramHeader).and_then(|space| {
            prepare_initial_stack(&space, parser, main, interpreter, argv, env)
        }) {
                Ok(stack) => stack,
                Err(_) => {
                    crate::memory::serial_write("[ELF-TEST] argv stack setup failed\r\n");
                    return Err(crate::process::ProcessError::InvalidUserContext);
                }
            };

        process.context.rip = interpreter.map_or(main.entry, |plan| plan.image.entry) as u64;
        process.context.rsp = initial_stack.rsp as u64;
        process.context.rflags = 0x202;
        process.context.rdi = initial_stack.argc as u64;
        process.context.rsi = initial_stack.argv as u64;
        process.context.rdx = initial_stack.envp as u64;
        process.entry_argc = initial_stack.argc;
        process.entry_argv = initial_stack.argv;
        process.entry_envp = initial_stack.envp;
        process.state = crate::process::ProcessState::Prepared;
        Ok(())
    });

    if prepared.is_err() {
        return Err(ElfError::InvalidProgramHeader);
    }

    Ok(())
}

pub const fn initial_user_stack() -> usize {
    USER_STACK_TOP & !0xF
}

#[cfg(feature = "boot-smoke-tests")]
mod handoff_smoke;
#[cfg(feature = "boot-smoke-tests")]
pub(crate) use handoff_smoke::run_handoff_smoke;

struct InitialStack {
    rsp: usize,
    argc: usize,
    argv: usize,
    envp: usize,
}

/// Dunit userspace exec ABI v1.
///
/// On process entry:
/// - `%rsp` points at the stack block below and is 8 mod 16, matching the
///   x86_64 SysV function-entry contract a Rust `_start` expects after `call`.
///   (A libc `crt0`/`crt1` — including musl's — re-aligns with `and $-16,%rsp`,
///   so this convention serves both.)
/// - `%rdi = argc`, `%rsi = argv`, `%rdx = envp` for no-libc Rust `_start`.
/// - Stack memory contains a SysV-style initial block:
///
/// ```text
/// rsp -> argc: u64
///        argv[0]: *const u8
///        ...
///        argv[argc - 1]: *const u8
///        NULL
///        envp[0]: *const u8
///        ...
///        NULL
///        auxv[0]: { a_type: u64, a_val: u64 }   (e.g. AT_PAGESZ, AT_RANDOM)
///        ...
///        { AT_NULL = 0, 0 }
///        padding, then NUL-terminated argv/env strings and the AT_RANDOM bytes
/// ```
///
/// The auxiliary vector is the piece a libc startup (musl `__libc_start_main`)
/// reads after the envp NULL; a no-libc Rust `_start` simply ignores everything
/// above `envp`. `envp` is intentionally minimal for now.
fn prepare_initial_stack(
    space: &AddressSpace,
    parser: &ElfParser,
    plan: &ImageLoadPlan<'_>,
    interpreter: Option<&InterpreterLoadPlan<'_>>,
    argv: &[impl AsRef<[u8]>],
    env: &[impl AsRef<[u8]>],
) -> Result<InitialStack, ElfError> {
    if argv.is_empty() || argv.len() > EXEC_ARGS_MAX || env.len() > EXEC_ARGS_MAX {
        return Err(ElfError::InvalidProgramHeader);
    }

    let mut sp = initial_user_stack();
    let mut argv_storage = [0; EXEC_ARGS_MAX];
    let mut env_storage = [0; EXEC_ARGS_MAX];
    let argv_ptrs = &mut argv_storage[..argv.len()];
    let env_ptrs = &mut env_storage[..env.len()];

    for (value, slot) in argv.iter().zip(argv_ptrs.iter_mut()).rev() {
        *slot = write_stack_string(space, &mut sp, value.as_ref())?;
    }
    for (value, slot) in env.iter().zip(env_ptrs.iter_mut()).rev() {
        *slot = write_stack_string(space, &mut sp, value.as_ref())?;
    }

    // 16 random bytes for the auxv AT_RANDOM entry (libc seeds its stack guard
    // / TLS canary from these). Written in the strings region before alignment.
    let mut random = [0u8; 16];
    crate::entropy::fill_bytes(&mut random);
    let random_ptr = write_stack_bytes(space, &mut sp, &random)?;

    // Use the actual mapped table when a LOAD contains it. musl derives its
    // static TLS template from these records, rather than the kernel's TCB.
    let phdr_address = match plan.program_headers.mapped_address {
        Some(address) => address,
        None => {
            // Header-less LOAD layouts are valid static ET_EXECs. With no
            // PT_PHDR load-bias record, absolute vaddrs remain valid when the
            // exact header table is copied into the bounded initial stack.
            write_stack_bytes(space, &mut sp, plan.program_headers.bytes)? as u64
        }
    };
    let auxv: [(u64, u64); 7] = [
        (AT_PHDR, phdr_address),
        (AT_PHENT, parser.header.phentsize as u64),
        (AT_PHNUM, parser.header.phnum as u64),
        (AT_ENTRY, plan.entry as u64),
        (AT_PAGESZ, PAGE_SIZE as u64),
        (AT_SECURE, 0),
        (AT_RANDOM, random_ptr as u64),
    ];

    // Final %rsp must be 8 mod 16. The auxv contributes an even number of words,
    // so it never changes the parity the pad below corrects for.
    let words = argv_ptrs.len() + env_ptrs.len() + 3;
    sp &= !0xF;
    if words % 2 == 0 {
        sp = sp.checked_sub(8).ok_or(ElfError::InvalidProgramHeader)?;
        write_user_u64(space, sp, 0)?;
    }

    // auxv, top-down: AT_NULL terminator highest, then entries (type at the
    // lower address of each pair). Order among non-NULL entries is irrelevant.
    push_user_u64(space, &mut sp, 0)?;
    push_user_u64(space, &mut sp, 0)?;
    if let Some(interpreter) = interpreter {
        push_user_u64(space, &mut sp, interpreter.base as u64)?;
        push_user_u64(space, &mut sp, AT_BASE)?;
    }
    for (a_type, a_val) in auxv.iter().rev() {
        push_user_u64(space, &mut sp, *a_val)?;
        push_user_u64(space, &mut sp, *a_type)?;
    }

    push_user_u64(space, &mut sp, 0)?;
    for ptr in env_ptrs.iter().rev() {
        push_user_u64(space, &mut sp, *ptr as u64)?;
    }
    let envp = sp;

    push_user_u64(space, &mut sp, 0)?;
    for ptr in argv_ptrs.iter().rev() {
        push_user_u64(space, &mut sp, *ptr as u64)?;
    }
    let argv_addr = sp;

    push_user_u64(space, &mut sp, argv_ptrs.len() as u64)?;

    if sp & 0xF != 8 {
        return Err(ElfError::InvalidProgramHeader);
    }

    Ok(InitialStack {
        rsp: sp,
        argc: argv_ptrs.len(),
        argv: argv_addr,
        envp,
    })
}

fn write_stack_string(
    space: &AddressSpace,
    sp: &mut usize,
    value: &[u8],
) -> Result<usize, ElfError> {
    if value.len() > EXEC_STRING_MAX {
        return Err(ElfError::InvalidProgramHeader);
    }

    let total = value.len() + 1;
    *sp = sp
        .checked_sub(total)
        .ok_or(ElfError::InvalidProgramHeader)?;
    write_user_bytes(space, *sp, value)?;
    write_user_bytes(space, *sp + value.len(), &[0])?;
    Ok(*sp)
}

/// Write raw bytes into the stack strings region and return their (16-aligned)
/// address — used for the auxv AT_RANDOM blob.
fn write_stack_bytes(
    space: &AddressSpace,
    sp: &mut usize,
    bytes: &[u8],
) -> Result<usize, ElfError> {
    *sp = sp
        .checked_sub(bytes.len())
        .ok_or(ElfError::InvalidProgramHeader)?;
    *sp &= !0xF;
    write_user_bytes(space, *sp, bytes)?;
    Ok(*sp)
}

fn push_user_u64(space: &AddressSpace, sp: &mut usize, value: u64) -> Result<(), ElfError> {
    *sp = sp.checked_sub(8).ok_or(ElfError::InvalidProgramHeader)?;
    write_user_u64(space, *sp, value)
}

fn write_user_u64(space: &AddressSpace, addr: usize, value: u64) -> Result<(), ElfError> {
    write_user_bytes(space, addr, &value.to_le_bytes())
}

fn write_user_bytes(space: &AddressSpace, addr: usize, bytes: &[u8]) -> Result<(), ElfError> {
    let mut written = 0;

    while written < bytes.len() {
        let user_addr = addr
            .checked_add(written)
            .ok_or(ElfError::InvalidProgramHeader)?;
        let page_left = PAGE_SIZE - (user_addr & (PAGE_SIZE - 1));
        let chunk_len = page_left.min(bytes.len() - written);
        let phys = space
            .translate_user_page(VirtualAddress::from_usize(user_addr))
            .map_err(|_| ElfError::InvalidProgramHeader)?
            .ok_or(ElfError::InvalidProgramHeader)?;
        let dst = crate::memory::vmm::phys_to_virt(phys.as_usize()) as *mut u8;

        unsafe {
            core::ptr::copy_nonoverlapping(bytes.as_ptr().add(written), dst, chunk_len);
        }

        written += chunk_len;
    }

    Ok(())
}

fn load_into_process_address_space(
    plan: &ImageLoadPlan<'_>,
    interpreter: Option<&InterpreterLoadPlan<'_>>,
    process: &mut Process,
) -> Result<(), ElfError> {
    let mut address_space = process
        .address_space_mut()
        .ok_or(ElfError::InvalidProgramHeader)?;

    load_into_address_space(plan, interpreter, &mut address_space)
}

fn load_into_address_space(
    plan: &ImageLoadPlan<'_>,
    interpreter: Option<&InterpreterLoadPlan<'_>>,
    address_space: &mut AddressSpace,
) -> Result<(), ElfError> {
    for segment in &plan.segments {
        load_segment_process(address_space, segment)?;
    }
    if let Some(interpreter) = interpreter {
        for segment in &interpreter.image.segments {
            load_segment_process(address_space, segment)?;
        }
    }

    // Stack: writable and non-executable (W^X). A classic missing-NX hole was
    // leaving the main user stack executable. Honor PT_GNU_STACK: only make the
    // stack executable if the ELF explicitly asks for it (a static musl binary
    // never does), otherwise map it NX.
    let mut stack_flags = PageFlags::WRITABLE | PageFlags::NO_EXECUTE;
    if plan.executable_stack {
        stack_flags.remove(PageFlags::NO_EXECUTE);
    }
    for page in 1..=(USER_STACK_SIZE / PAGE_SIZE) {
        let virt = VirtualAddress::from_usize(USER_STACK_TOP - (page * PAGE_SIZE));
        ensure_process_page(address_space, virt, stack_flags)?;
    }

    Ok(())
}

struct TlsTemplate<'a> {
    image: &'a [u8],
    mem_size: usize,
    align: usize,
}

fn initial_tls<'a>(parser: &ElfParser<'a>) -> Result<Option<TlsTemplate<'a>>, ElfError> {
    let mut tls = None;
    for ph in parser.program_headers()? {
        if ph.p_type != PT_TLS {
            continue;
        }
        if tls.is_some() || ph.p_filesz > ph.p_memsz {
            return Err(ElfError::InvalidProgramHeader);
        }
        let start = ph.p_offset as usize;
        let end = start
            .checked_add(ph.p_filesz as usize)
            .ok_or(ElfError::InvalidProgramHeader)?;
        if end > parser.data.len() || ph.p_memsz == 0 || ph.p_memsz > 1024 * 1024 {
            return Err(ElfError::InvalidProgramHeader);
        }
        let align = (ph.p_align as usize).max(1);
        if !align.is_power_of_two() || align > PAGE_SIZE {
            return Err(ElfError::InvalidProgramHeader);
        }
        tls = Some(TlsTemplate { image: &parser.data[start..end], mem_size: ph.p_memsz as usize, align });
    }
    Ok(tls)
}

fn install_initial_tls(parser: &ElfParser, process: &mut Process) -> Result<(), ElfError> {
    if let Some(template) = initial_tls(parser)? {
        process
            .install_tls_template(template.image, template.mem_size, template.align)
            .map_err(|_| ElfError::InvalidProgramHeader)?;
    }
    Ok(())
}

fn load_segment_process(
    address_space: &mut AddressSpace,
    segment: &LoadSegment<'_>,
) -> Result<(), ElfError> {
    let mut flags = PageFlags::USER;
    if segment.flags & PF_W != 0 {
        flags |= PageFlags::WRITABLE;
    }
    if segment.flags & PF_X == 0 {
        flags |= PageFlags::NO_EXECUTE;
    }

    for page_addr in segment.pages.clone().step_by(PAGE_SIZE) {
        let virt = VirtualAddress::from_usize(page_addr);
        let phys = ensure_process_page(address_space, virt, flags)?;
        let dst_page = crate::memory::vmm::phys_to_virt(phys.as_usize()) as *mut u8;

        let copy_start = page_addr.max(segment.start);
        let copy_end = (page_addr + PAGE_SIZE).min(segment.start + segment.bytes.len());
        if copy_start < copy_end {
            let src_offset = copy_start - segment.start;
            let dst_offset = copy_start - page_addr;
            let copy_len = copy_end - copy_start;
            unsafe {
                core::ptr::copy_nonoverlapping(
                    segment.bytes.as_ptr().add(src_offset),
                    dst_page.add(dst_offset),
                    copy_len,
                );
            }
        }
    }

    Ok(())
}

fn ensure_process_page(
    address_space: &mut AddressSpace,
    virt: VirtualAddress,
    flags: PageFlags,
) -> Result<PhysicalAddress, ElfError> {
    match address_space.translate_user_page(virt) {
        Ok(Some(phys)) => {
            let phys = PhysicalAddress(align_down(phys.as_usize(), PAGE_SIZE));
            let existing_flags = address_space
                .user_page_flags(virt)
                .ok()
                .flatten()
                .unwrap_or(PageFlags::empty());
            let mut merged_flags = existing_flags | flags | PageFlags::USER;
            if !existing_flags.contains(PageFlags::NO_EXECUTE)
                || !flags.contains(PageFlags::NO_EXECUTE)
            {
                merged_flags.remove(PageFlags::NO_EXECUTE);
            }
            // W^X: when two segments share a page (e.g. a writable segment next
            // to an executable one), never leave the result writable AND
            // executable. Writable wins — force NX.
            if merged_flags.contains(PageFlags::WRITABLE) {
                merged_flags.insert(PageFlags::NO_EXECUTE);
            }
            address_space
                .protect_user_page(virt, merged_flags, true)
                .map_err(|_| ElfError::InvalidProgramHeader)?;
            Ok(phys)
        }
        Ok(None) => address_space
            .map_user_page(virt, flags)
            .map_err(|error| match error {
                crate::memory::vmm::AddressSpaceError::OutOfMemory => ElfError::OutOfMemory,
                _ => ElfError::InvalidProgramHeader,
            }),
        Err(_) => Err(ElfError::InvalidProgramHeader),
    }
}
