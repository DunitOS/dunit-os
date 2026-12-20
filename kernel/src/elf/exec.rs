//! Detached construction of a native v1 process image. Never changes CR3.
use super::*;
use alloc::sync::Arc;
use crate::memory::vmm::AddressSpaceError;
use crate::process::{CpuContext, FpuState, USER_MMAP_BASE};
use crate::sync::SpinLock;

const MAX_LOAD_BYTES: usize = 16 * 1024 * 1024;

pub(crate) struct PreparedExec {
    pub address_space: Arc<SpinLock<AddressSpace>>,
    pub context: CpuContext,
    pub fpu_state: Arc<FpuState>,
    pub fs_base: u64,
    pub tls_image: Vec<u8>,
    pub tls_mem_size: usize,
    pub tls_align: usize,
    pub tls_allocation: Option<(usize, usize)>,
    pub next_mmap_addr: usize,
}

fn memory_error(error: AddressSpaceError) -> ElfError {
    match error {
        AddressSpaceError::OutOfMemory => ElfError::OutOfMemory,
        _ => ElfError::InvalidProgramHeader,
    }
}

pub(crate) fn prepare_exec(
    bytes: &[u8],
    argv: &[&[u8]],
    envp: &[&[u8]],
) -> Result<PreparedExec, ElfError> {
    let parser = ElfParser::new(bytes)?;
    let plan = parser.bounded_boot_plan(PAGE_SIZE..USER_STACK_TOP - USER_STACK_SIZE, MAX_LOAD_BYTES)?;
    let entry_page = align_down(plan.entry, PAGE_SIZE);
    // Spawn supports adjacent legacy LOADs sharing a page. For exec an NX
    // entry after the writable-wins merge is not a publishable image.
    if plan.segments.iter().any(|segment| segment.flags & PF_W != 0 && segment.pages.contains(&entry_page)) {
        return Err(ElfError::InvalidProgramHeader);
    }
    let template = initial_tls(&parser)?;
    let mut tls_image = Vec::new();
    let mut tls_mem_size = 0;
    let mut tls_align = 1;
    let mut tls_allocation = None;
    let mut next_mmap_addr = USER_MMAP_BASE;
    let mut fs_base = 0;
    let mut address_space = AddressSpace::new().map_err(memory_error)?;
    load_into_address_space(&plan, None, &mut address_space)?;
    if let Some(template) = template {
        let (tls_size, len) = crate::process::static_tls_layout(template.mem_size, template.align)
            .map_err(|_| ElfError::InvalidProgramHeader)?;
        let base = USER_MMAP_BASE;
        let end = base.checked_add(len).ok_or(ElfError::InvalidProgramHeader)?;
        if plan.segments.iter().any(|segment| base < segment.pages.end && end > segment.pages.start) {
            return Err(ElfError::InvalidProgramHeader);
        }
        tls_image.try_reserve_exact(template.image.len()).map_err(|_| ElfError::OutOfMemory)?;
        tls_image.extend_from_slice(template.image);
        for page in (base..end).step_by(PAGE_SIZE) {
            address_space.map_user_page(VirtualAddress(page), PageFlags::WRITABLE | PageFlags::NO_EXECUTE)
                .map_err(memory_error)?;
        }
        fs_base = crate::process::write_static_tls(&address_space, base, tls_size, &tls_image)
            .map_err(|_| ElfError::InvalidProgramHeader)? as u64;
        tls_mem_size = template.mem_size;
        tls_align = template.align;
        tls_allocation = Some((base, len));
        next_mmap_addr = end;
    }
    let stack = prepare_initial_stack(&address_space, &parser, &plan, None, argv, envp)?;
    let context = CpuContext {
        rip: plan.entry as u64,
        rsp: stack.rsp as u64,
        rflags: 0x202,
        rdi: stack.argc as u64,
        rsi: stack.argv as u64,
        rdx: stack.envp as u64,
        ..CpuContext::new()
    };
    Ok(PreparedExec {
        address_space: Arc::try_new(SpinLock::new(address_space)).map_err(|_| ElfError::OutOfMemory)?,
        context,
        fpu_state: Arc::try_new(FpuState::new()).map_err(|_| ElfError::OutOfMemory)?,
        fs_base,
        tls_image,
        tls_mem_size,
        tls_align,
        tls_allocation,
        next_mmap_addr,
    })
}
