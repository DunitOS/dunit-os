//! x86-64 variant II TLS placement, shared by spawn/thread/exec.
use super::*;

pub(crate) fn static_tls_layout(mem_size: usize, align: usize) -> Result<(usize, usize), ProcessError> {
    if mem_size == 0 || !align.is_power_of_two() {
        return Err(ProcessError::InvalidMemoryRange);
    }
    let tls_size = mem_size.checked_add(align - 1)
        .map(|value| value & !(align - 1)).ok_or(ProcessError::InvalidMemoryRange)?;
    let mapped_length = tls_size.checked_add(core::mem::size_of::<u64>())
        .and_then(|value| value.checked_add(USER_PAGE_SIZE - 1))
        .map(|value| value & !(USER_PAGE_SIZE - 1)).ok_or(ProcessError::InvalidMemoryRange)?;
    Ok((tls_size, mapped_length))
}

pub(crate) fn write_static_tls(
    space: &AddressSpace, base: usize, tls_size: usize, image: &[u8],
) -> Result<usize, ProcessError> {
    write_tls_bytes(space, base, image)?;
    // TLS data is below FS base; FS:0 contains the thread pointer itself.
    let thread_pointer = base.checked_add(tls_size).ok_or(ProcessError::InvalidMemoryRange)?;
    write_tls_bytes(space, thread_pointer, &(thread_pointer as u64).to_le_bytes())?;
    Ok(thread_pointer)
}

fn write_tls_bytes(space: &AddressSpace, base: usize, bytes: &[u8]) -> Result<(), ProcessError> {
    let mut copied = 0;
    while copied < bytes.len() {
        let addr = base.checked_add(copied).ok_or(ProcessError::InvalidMemoryRange)?;
        let chunk = (USER_PAGE_SIZE - (addr & (USER_PAGE_SIZE - 1))).min(bytes.len() - copied);
        let phys = space.translate_user_page(VirtualAddress(addr))
            .map_err(|_| ProcessError::InvalidMemoryRange)?.ok_or(ProcessError::InvalidMemoryRange)?;
        unsafe {
            core::ptr::copy_nonoverlapping(bytes.as_ptr().add(copied),
                crate::memory::vmm::phys_to_virt(phys.as_usize()) as *mut u8, chunk);
        }
        copied += chunk;
    }
    Ok(())
}
