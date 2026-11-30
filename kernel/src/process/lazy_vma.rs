//! Demand-paged read-only file VMAs and shared page-cache fault handling (`P2`).
use super::*;
use crate::fs::page_cache::{self, CacheKey};
use crate::memory::vmm::{PageFlags, VirtualAddress};

pub(crate) struct LazyVfsFd(pub crate::fs::vfs::FileDescriptor);

impl Drop for LazyVfsFd {
    fn drop(&mut self) {
        if let Some(mut vfs) = crate::fs::vfs::get_vfs() {
            let _ = vfs.close(self.0);
        }
    }
}

#[derive(Clone)]
pub(crate) struct LazyFileVma {
    pub start: usize,
    pub end: usize,
    pub vfs_fd: Arc<LazyVfsFd>,
    pub file_offset: u64,
    pub file_size: u64,
    pub backend_ptr: usize,
    pub file_id: u64,
    pub writable: bool,
    pub executable: bool,
    pub present: bool,
    pub shared: bool,
}

#[derive(Default)]
pub(crate) struct RetiredLazy {
    pub frames: Vec<PhysicalAddress>,
    pub vfs_fds: Vec<Arc<LazyVfsFd>>,
}

impl Drop for RetiredLazy {
    fn drop(&mut self) {
        for frame in core::mem::take(&mut self.frames) {
            page_cache::release_frame(frame);
        }
        drop(core::mem::take(&mut self.vfs_fds));
    }
}

pub(super) fn covers_page(vmas: &[LazyFileVma], page: usize) -> Option<&LazyFileVma> {
    vmas.iter().find(|v| page >= v.start && page < v.end)
}

pub(super) fn first_conflict_end(vmas: &[LazyFileVma], start: usize, end: usize) -> Option<usize> {
    vmas.iter()
        .find(|v| start < v.end && end > v.start)
        .map(|v| v.end)
}

pub(super) fn trim_range(
    vmas: &mut Vec<LazyFileVma>,
    cached_pages: &mut BTreeMap<usize, PhysicalAddress>,
    start: usize,
    end: usize,
    retired: &mut RetiredLazy,
) {
    let old = core::mem::take(vmas);
    for vma in old {
        if vma.end <= start || vma.start >= end {
            vmas.push(vma);
            continue;
        }
        if vma.start < start {
            let mut left = vma.clone();
            left.end = start;
            vmas.push(left);
        }
        if vma.end > end {
            let delta = (end - vma.start) as u64;
            let mut right = vma.clone();
            right.start = end;
            right.file_offset = right.file_offset.saturating_add(delta);
            vmas.push(right);
        }
        // Any remaining clones hold the retained `Arc<LazyVfsFd>`; dropping `vma`
        // moves the last reference into `retired` outside Process locks.
        retired.vfs_fds.push(vma.vfs_fd);
    }

    let keys: Vec<usize> = cached_pages
        .range(start..end)
        .map(|(&addr, _)| addr)
        .collect();
    for addr in keys {
        if let Some(frame) = cached_pages.remove(&addr) {
            retired.frames.push(frame);
        }
    }
}

#[derive(Clone, Copy)]
struct FaultSpec {
    vfs_fd: u32,
    file_offset: u64,
    file_size: u64,
    backend_ptr: usize,
    file_id: u64,
}

fn fault_page_into_current_inner(
    page: usize,
    enforce_vma_present: bool,
    want_write: bool,
    want_exec: bool,
) -> bool {
    let spec = with_current_process(|process| {
        let vma = covers_page(&process.lazy_vmas, page)?;
        if enforce_vma_present && !vma.present {
            return None;
        }
        if want_write && !vma.writable {
            return None;
        }
        if want_exec && !vma.executable {
            return None;
        }
        Some(FaultSpec {
            vfs_fd: vma.vfs_fd.0,
            file_offset: vma.file_offset.saturating_add((page - vma.start) as u64),
            file_size: vma.file_size,
            backend_ptr: vma.backend_ptr,
            file_id: vma.file_id,
        })
    })
    .flatten();

    let Some(spec) = spec else {
        return false;
    };

    let key = CacheKey {
        backend_ptr: spec.backend_ptr,
        file_id: spec.file_id,
        page_index: spec.file_offset / USER_PAGE_SIZE as u64,
    };
    let frame = match page_cache::get_or_populate(key, |buf| {
        if spec.file_offset < spec.file_size {
            let avail = (spec.file_size - spec.file_offset).min(USER_PAGE_SIZE as u64) as usize;
            let mut done = 0usize;
            while done < avail {
                let mut vfs = crate::fs::vfs::get_vfs().ok_or(-5i64)?;
                let n = vfs
                    .read_at(
                        spec.vfs_fd,
                        spec.file_offset + done as u64,
                        &mut buf[done..avail],
                    )
                    .map_err(|_| -5i64)?;
                if n == 0 {
                    break;
                }
                done += n;
            }
        }
        Ok(())
    }) {
        Ok(frame) => frame,
        Err(_) => return false,
    };

    let installed = with_current_process_mut(|process| {
        let Some(vma) = covers_page(&process.lazy_vmas, page) else {
            return Ok(false);
        };
        if (enforce_vma_present && !vma.present)
            || (want_write && !vma.writable)
            || (want_exec && !vma.executable)
        {
            return Ok(false);
        }
        let vma_exec = vma.executable;
        let Some(mut space) = process.address_space_mut() else {
            return Ok(false);
        };
        if space
            .translate_user_page(VirtualAddress(page))
            .ok()
            .flatten()
            .is_some()
        {
            return Ok(true);
        }
        let flags = if vma_exec {
            PageFlags::empty()
        } else {
            PageFlags::NO_EXECUTE
        };
        // Cache frames are strictly mapped read-only in hardware page tables;
        // writable private transitions CoW-break cleanly before enabling WRITABLE.
        if space.map_user_frame(VirtualAddress(page), frame, flags).is_err() {
            return Err(());
        }
        drop(space);
        process.cached_pages.insert(page, frame);
        Ok(true)
    });

    match installed {
        Some(Ok(true)) => {
            // If `translate_user_page` raced and was already present, `cached_pages`
            // wasn't updated with our extra ref, so release the duplicate ref when needed.
            let owns_this_frame = with_current_process(|p| p.cached_pages.get(&page).copied())
                .flatten()
                == Some(frame);
            if !owns_this_frame {
                page_cache::release_frame(frame);
            }
            true
        }
        _ => {
            page_cache::release_frame(frame);
            false
        }
    }
}

fn fault_page_into_current(page: usize, want_write: bool, want_exec: bool) -> bool {
    fault_page_into_current_inner(page, true, want_write, want_exec)
}

/// Handle a user-mode page fault when `cr2` lies inside a lazy file VMA.
pub fn try_handle_page_fault(cr2: u64, err_code: u64) -> bool {
    let present = (err_code & (1 << 0)) != 0;
    let write = (err_code & (1 << 1)) != 0;
    let exec = (err_code & (1 << 4)) != 0;
    if present || cr2 == 0 || cr2 >= USER_ADDRESS_END {
        return false;
    }
    let page = (cr2 as usize) & !(USER_PAGE_SIZE - 1);
    fault_page_into_current(page, write, exec)
}

/// Populate any missing lazy VMA pages spanning `[ptr, ptr + len)` before a
/// syscall validates/copies user memory.
pub(crate) fn ensure_current_lazy_pages(ptr: u64, len: usize, writable: bool) -> bool {
    if len == 0 {
        return true;
    }
    let Some(end_u64) = ptr.checked_add(len as u64 - 1) else {
        return false;
    };
    if end_u64 >= USER_ADDRESS_END {
        return false;
    }
    let first = (ptr as usize) & !(USER_PAGE_SIZE - 1);
    let last = (end_u64 as usize) & !(USER_PAGE_SIZE - 1);
    let mut page = first;
    loop {
        let needs_fault = with_current_process(|process| {
            let space = process.address_space()?;
            if space
                .translate_user_page(VirtualAddress(page))
                .ok()
                .flatten()
                .is_some()
            {
                return Some(false);
            }
            Some(covers_page(&process.lazy_vmas, page).is_some())
        })
        .flatten();
        match needs_fault {
            Some(true) => {
                if !fault_page_into_current(page, writable, false) {
                    return false;
                }
            }
            Some(false) => {}
            None => return false,
        }
        if page == last {
            break;
        }
        page += USER_PAGE_SIZE;
    }
    true
}

pub(crate) fn map_current_lazy_file(
    requested_addr: usize,
    length: usize,
    vfs_fd: u32,
    file_offset: u64,
    file_size: u64,
    backend_ptr: usize,
    file_id: u64,
    executable: bool,
    present: bool,
    shared: bool,
    fixed: bool,
) -> Result<usize, ProcessError> {
    let retained_fd = Arc::new(LazyVfsFd(vfs_fd));
    let mut retired = RetiredLazy::default();
    let res = with_current_process_mut(|process| {
        if process.is_kernel || length == 0 || (fixed && requested_addr == 0) {
            return Err(ProcessError::InvalidMemoryRange);
        }
        let map_length = length
            .checked_add(USER_PAGE_SIZE - 1)
            .map(|value| value & !(USER_PAGE_SIZE - 1))
            .ok_or(ProcessError::InvalidMemoryRange)?;
        let mut start = if requested_addr == 0 {
            process.next_mmap_addr
        } else {
            if requested_addr & (USER_PAGE_SIZE - 1) != 0 {
                return Err(ProcessError::InvalidMemoryRange);
            }
            requested_addr
        };
        let mut end = start
            .checked_add(map_length)
            .ok_or(ProcessError::InvalidMemoryRange)?;
        if start < USER_MMAP_BASE || end > USER_MMAP_END {
            return Err(ProcessError::InvalidMemoryRange);
        }

        if fixed {
            for (&usable, &len) in &process.guard_regions {
                let reservation_start = usable - USER_PAGE_SIZE;
                let reservation_end = usable + len + USER_PAGE_SIZE;
                if start < reservation_end && end > reservation_start {
                    return Err(ProcessError::InvalidMemoryRange);
                }
            }
            for page in (start..end).step_by(USER_PAGE_SIZE) {
                if process.shared_pages.contains_key(&page) {
                    return Err(ProcessError::AddressInUse);
                }
            }
            trim_range(
                &mut process.lazy_vmas,
                &mut process.cached_pages,
                start,
                end,
                &mut retired,
            );
            let mut space = process
                .address_space
                .as_ref()
                .ok_or(ProcessError::NoAddressSpace)?
                .lock();
            for page in (start..end).step_by(USER_PAGE_SIZE) {
                let _ = space.unmap_user_page(VirtualAddress(page));
            }
        } else {
            let space = process
                .address_space
                .as_ref()
                .ok_or(ProcessError::NoAddressSpace)?
                .lock();
            if requested_addr == 0 {
                loop {
                    let mut conflict = None;
                    for (&usable, &len) in &process.guard_regions {
                        let reservation_start = usable - USER_PAGE_SIZE;
                        let reservation_end = usable + len + USER_PAGE_SIZE;
                        if start < reservation_end && end > reservation_start {
                            conflict = Some(reservation_end);
                            break;
                        }
                    }
                    if conflict.is_none() {
                        conflict = first_conflict_end(&process.lazy_vmas, start, end);
                    }
                    if conflict.is_none() {
                        let mut page = start;
                        while page < end {
                            match space.translate_user_page(VirtualAddress(page)) {
                                Ok(None) => page += USER_PAGE_SIZE,
                                Ok(Some(_)) => {
                                    conflict = Some(page + USER_PAGE_SIZE);
                                    break;
                                }
                                Err(_) => return Err(ProcessError::InvalidMemoryRange),
                            }
                        }
                    }
                    let Some(next_start) = conflict else {
                        break;
                    };
                    start = next_start;
                    end = start
                        .checked_add(map_length)
                        .ok_or(ProcessError::InvalidMemoryRange)?;
                    if end > USER_MMAP_END {
                        return Err(ProcessError::OutOfMemory);
                    }
                }
            } else {
                for (&usable, &len) in &process.guard_regions {
                    let reservation_start = usable - USER_PAGE_SIZE;
                    let reservation_end = usable + len + USER_PAGE_SIZE;
                    if start < reservation_end && end > reservation_start {
                        return Err(ProcessError::AddressInUse);
                    }
                }
                if first_conflict_end(&process.lazy_vmas, start, end).is_some() {
                    return Err(ProcessError::AddressInUse);
                }
                for page in (start..end).step_by(USER_PAGE_SIZE) {
                    match space.translate_user_page(VirtualAddress(page)) {
                        Ok(None) => {}
                        Ok(Some(_)) => return Err(ProcessError::AddressInUse),
                        Err(_) => return Err(ProcessError::InvalidMemoryRange),
                    }
                }
            }
        }

        if !fixed && requested_addr == 0 {
            process.next_mmap_addr = process.next_mmap_addr.max(end);
        }
        process.lazy_vmas.push(LazyFileVma {
            start,
            end,
            vfs_fd: retained_fd,
            file_offset,
            file_size,
            backend_ptr,
            file_id,
            writable: false,
            executable,
            present,
            shared,
        });
        Ok(start)
    });
    drop(retired);
    res.ok_or(ProcessError::NoCurrentProcess)?
}

pub(crate) fn unmap_current_range(start: usize, length: usize) -> Result<(), ProcessError> {
    let mut retired = RetiredLazy::default();
    let res = with_current_process_mut(|process| {
        process.unmap_range_with_retired(start, length, &mut retired)
    });
    drop(retired);
    res.ok_or(ProcessError::NoCurrentProcess)?
}

pub(crate) fn protect_current_range(
    start: usize,
    length: usize,
    writable: bool,
    executable: bool,
    present: bool,
) -> Result<(), ProcessError> {
    let end = vm_range_bounds(start, length, USER_PAGE_SIZE)?;
    // Materialize any lazy pages in range outside Process locks first.
    let plan: Vec<(usize, bool)> = with_current_process(|process| {
        let mut out = Vec::new();
        for page in (start..end).step_by(USER_PAGE_SIZE) {
            if let Some(vma) = covers_page(&process.lazy_vmas, page) {
                if vma.shared && writable {
                    return Err(ProcessError::InvalidMemoryRange);
                }
                out.push((page, vma.executable));
            }
        }
        Ok(out)
    })
    .ok_or(ProcessError::NoCurrentProcess)??;

    for (page, _) in &plan {
        let mapped = with_current_process(|process| {
            process
                .address_space()
                .and_then(|s| s.translate_user_page(VirtualAddress(*page)).ok().flatten())
                .is_some()
        })
        .unwrap_or(false);
        if !mapped && !fault_page_into_current_inner(*page, false, false, false) {
            return Err(ProcessError::InvalidMemoryRange);
        }
    }

    let mut retired = RetiredLazy::default();
    let res = with_current_process_mut(|process| {
        if writable {
            for (page, _) in &plan {
                if covers_page(&process.lazy_vmas, *page).is_some_and(|v| v.shared) {
                    return Err(ProcessError::InvalidMemoryRange);
                }
            }
            // CoW-break any page-cache-backed pages before marking WRITABLE so
            // writes never mutate shared cache frames.
            for page in (start..end).step_by(USER_PAGE_SIZE) {
                if let Some(shared_frame) = process.cached_pages.remove(&page) {
                    let mut buf = [0u8; USER_PAGE_SIZE];
                    unsafe {
                        core::ptr::copy_nonoverlapping(
                            crate::memory::vmm::phys_to_virt(shared_frame.as_usize()) as *const u8,
                            buf.as_mut_ptr(),
                            USER_PAGE_SIZE,
                        );
                    }
                    let map_res = {
                        let mut space = process
                            .address_space
                            .as_ref()
                            .ok_or(ProcessError::NoAddressSpace)?
                            .lock();
                        let _ = space.unmap_user_page(VirtualAddress(page));
                        if space
                            .map_user_page(VirtualAddress(page), PageFlags::NO_EXECUTE)
                            .is_err()
                        {
                            Err(ProcessError::OutOfMemory)
                        } else {
                            if let Ok(Some(priv_frame)) =
                                space.translate_user_page(VirtualAddress(page))
                            {
                                unsafe {
                                    core::ptr::copy_nonoverlapping(
                                        buf.as_ptr(),
                                        crate::memory::vmm::phys_to_virt(priv_frame.as_usize())
                                            as *mut u8,
                                        USER_PAGE_SIZE,
                                    );
                                }
                            }
                            Ok(())
                        }
                    };
                    if let Err(err) = map_res {
                        process.cached_pages.insert(page, shared_frame);
                        return Err(err);
                    }
                    retired.frames.push(shared_frame);
                }
            }
            trim_range(
                &mut process.lazy_vmas,
                &mut process.cached_pages,
                start,
                end,
                &mut retired,
            );
        }
        process.protect_range(start, length, writable, executable, present)
    });
    drop(retired);
    res.ok_or(ProcessError::NoCurrentProcess)?
}
