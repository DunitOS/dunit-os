//! Demand-paged file & large anonymous VMAs and shared page-cache fault handling (`P2`).
use super::*;
use crate::fs::page_cache::{self, CacheKey};
use crate::memory::pmm::get_pmm;
use crate::memory::vmm::{phys_to_virt, AddressSpace, PageFlags, VirtualAddress};

pub(crate) const ANON_LAZY_THRESHOLD: usize = 256 * 1024;

pub(crate) struct LazyVfsFd(pub crate::fs::vfs::FileDescriptor);

impl Drop for LazyVfsFd {
    fn drop(&mut self) {
        let _ = crate::fs::vfs::close_fd(self.0);
    }
}

#[derive(Clone)]
pub(crate) struct LazyFileSpec {
    pub vfs_fd: Arc<LazyVfsFd>,
    pub file_offset: u64,
    pub file_size: u64,
    pub backend_ptr: usize,
    pub file_id: u64,
    pub shared: bool,
}

impl LazyFileSpec {
    fn offset_at(&self, delta: usize) -> u64 {
        self.file_offset.saturating_add(delta as u64)
    }

    fn snapshot_at(&self, delta: usize) -> Self {
        let mut snapshot = self.clone();
        snapshot.file_offset = self.offset_at(delta);
        snapshot
    }

    fn matches_page(&self, vma: &LazyVma, page: usize) -> bool {
        matches!(&vma.backing, LazyBacking::File(current)
            if Arc::ptr_eq(&current.vfs_fd, &self.vfs_fd)
                && current.offset_at(page - vma.start) == self.file_offset)
    }
}

#[derive(Clone)]
pub(crate) enum LazyBacking {
    File(LazyFileSpec),
    Anon,
}

#[derive(Clone)]
pub(crate) struct LazyVma {
    pub start: usize,
    pub end: usize,
    pub writable: bool,
    pub executable: bool,
    pub present: bool,
    pub backing: LazyBacking,
}

impl LazyVma {
    fn is_shared_file(&self) -> bool {
        matches!(&self.backing, LazyBacking::File(spec) if spec.shared)
    }

    fn retarget_start(&mut self, new_start: usize) {
        if let LazyBacking::File(spec) = &mut self.backing {
            spec.file_offset = spec.offset_at(new_start.saturating_sub(self.start));
        }
        self.start = new_start;
    }

    fn retire_into(self, retired: &mut RetiredLazy) {
        if let LazyBacking::File(spec) = self.backing {
            retired.vfs_fds.push(spec.vfs_fd);
        }
    }
}

#[derive(Default)]
pub(crate) struct RetiredLazy {
    pub(super) owned: crate::memory::vmm::RetiredUserFrames,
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

pub(super) fn covers_page(vmas: &[LazyVma], page: usize) -> Option<&LazyVma> {
    vmas.iter().find(|v| page >= v.start && page < v.end)
}

pub(super) fn first_conflict_end(vmas: &[LazyVma], start: usize, end: usize) -> Option<usize> {
    vmas.iter()
        .find(|v| start < v.end && end > v.start)
        .map(|v| v.end)
}

/// Checks that every page in `[start, end)` is either covered by a `LazyVma` or
/// already mapped in `space`. Check entire eager runs between the lazy VMAs.
pub(super) fn range_is_covered(
    vmas: &[LazyVma],
    space: &AddressSpace,
    start: usize,
    end: usize,
    allow_lazy_files: bool,
) -> Result<bool, ProcessError> {
    let mut page = start;
    while page < end {
        let mut eager_end = end;
        let mut lazy_end = None;
        for vma in vmas {
            if !allow_lazy_files && !matches!(vma.backing, LazyBacking::Anon) {
                continue;
            }
            if vma.start > page {
                eager_end = eager_end.min(vma.start);
            } else if vma.end > page {
                lazy_end = Some(vma.end.min(end));
                break;
            }
        }
        if let Some(next) = lazy_end {
            page = next;
        } else {
            if !space.mapped_range_is_covered(page, eager_end)
                .map_err(|_| ProcessError::InvalidMemoryRange)?
            {
                return Ok(false);
            }
            page = eager_end;
        }
    }
    Ok(true)
}

pub(super) fn trim_range(
    vmas: &mut Vec<LazyVma>,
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
            let mut right = vma.clone();
            right.retarget_start(end);
            vmas.push(right);
        }
        vma.retire_into(retired);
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

impl Process {
    fn check_shared_protection(&self, start: usize, end: usize, writable: bool,
        executable: bool) -> Result<(), ProcessError> {
        for (_, page) in self.shared_pages.range(start..end) {
            if let Some(max_writable) = page.ceiling {
                if executable || (writable && !max_writable) {
                    return Err(ProcessError::InvalidMemoryRange);
                }
            }
        }
        Ok(())
    }

    pub fn protect_range(
        &mut self, start: usize, length: usize, writable: bool,
        executable: bool, present: bool,
    ) -> Result<(), ProcessError> {
        let end = vm_range_bounds(start, length, USER_PAGE_SIZE)?;
        self.check_shared_protection(start, end, writable, executable)?;
        for (usable, len) in &self.guard_regions {
            if start <= *usable - USER_PAGE_SIZE && end > *usable - USER_PAGE_SIZE
                || start <= *usable + *len && end > *usable + *len {
                return Err(ProcessError::InvalidMemoryRange);
            }
        }
        let needs_edit = |vma: &LazyVma| {
            matches!(vma.backing, LazyBacking::Anon)
                && vma.start < end
                && start < vma.end
                && (vma.writable, vma.executable, vma.present) != (writable, executable, present)
        };
        let splits: usize = self.lazy_vmas.iter().filter(|vma| needs_edit(vma))
            .map(|vma| usize::from(vma.start < start) + usize::from(vma.end > end))
            .sum();
        self.lazy_vmas.try_reserve(splits).map_err(|_| ProcessError::OutOfMemory)?;
        let flags = (if writable { PageFlags::WRITABLE } else { PageFlags::empty() })
            | (if executable { PageFlags::empty() } else { PageFlags::NO_EXECUTE });
        {
            let mut address_space = self
                .address_space
                .as_ref()
                .ok_or(ProcessError::NoAddressSpace)?
                .lock();
            if !range_is_covered(&self.lazy_vmas, &address_space, start, end, !writable)? {
                return Err(ProcessError::InvalidMemoryRange);
            }
            address_space
                .protect_mapped_in_range(start, end, flags, present)
                .map_err(|_| ProcessError::InvalidMemoryRange)?;
        }
        for index in 0..self.lazy_vmas.len() {
            let vma = &mut self.lazy_vmas[index];
            if !needs_edit(vma) {
                continue;
            }
            let left = (vma.start < start).then(|| {
                let mut left = vma.clone();
                left.end = start;
                left
            });
            let right = (vma.end > end).then(|| {
                let mut right = vma.clone();
                right.start = end;
                right
            });
            vma.start = vma.start.max(start);
            vma.end = vma.end.min(end);
            (vma.writable, vma.executable, vma.present) = (writable, executable, present);
            self.lazy_vmas.extend(left.into_iter().chain(right));
        }
        Ok(())
    }
}

#[cfg(feature = "boot-smoke-tests")]
pub(super) fn verify_anon_protection(process: &mut Process) {
    let size = ANON_LAZY_THRESHOLD;
    let base = process.map_anonymous(0, size, true, false, false, true)
        .expect("anonymous protection test reservation");
    let middle = base + USER_PAGE_SIZE;
    let count = process.lazy_vmas.len();
    process.protect_range(middle, USER_PAGE_SIZE, true, false, true)
        .expect("unchanged anonymous subrange");
    assert_eq!(process.lazy_vmas.len(), count);

    process.protect_range(middle, USER_PAGE_SIZE, false, false, false)
        .expect("restrict anonymous subrange");
    assert_eq!(process.lazy_vmas.len(), count + 2);
    assert!(covers_page(&process.lazy_vmas, base).unwrap().writable);
    assert!(!covers_page(&process.lazy_vmas, middle).unwrap().present);
    assert!(covers_page(&process.lazy_vmas, middle + USER_PAGE_SIZE).unwrap().writable);
    process.unmap_range(base, size).expect("release tested reservation");
}

enum FaultAction {
    File(LazyFileSpec),
    Anon,
}

fn log_oom_fault(pid: u64, page: usize) {
    let mut line = crate::FmtBuf::new();
    line.push_str("[OOM] pid=");
    line.push_u64(pid);
    line.push_str(" fault cr2=");
    line.push_u64(page as u64);
    line.push_str(" out of physical memory\r\n");
    crate::serial_write(line.as_str());
}

fn fault_page_into_current_inner(
    page: usize,
    enforce_vma_present: bool,
    want_write: bool,
    want_exec: bool,
) -> bool {
    let plan = with_current_process(|process| {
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
        let action = match &vma.backing {
            LazyBacking::File(spec) => FaultAction::File(spec.snapshot_at(page - vma.start)),
            LazyBacking::Anon => FaultAction::Anon,
        };
        Some((process.pid.0, action))
    })
    .flatten();

    let Some((pid, action)) = plan else {
        return false;
    };

    match action {
        FaultAction::File(file) => {
            fault_file_page(pid, page, enforce_vma_present, want_write, want_exec, file)
        }
        FaultAction::Anon => {
            fault_anon_page(pid, page, enforce_vma_present, want_write, want_exec)
        }
    }
}

fn fault_file_page(
    pid: u64,
    page: usize,
    enforce_vma_present: bool,
    want_write: bool,
    want_exec: bool,
    file: LazyFileSpec,
) -> bool {
    let file_offset = file.file_offset;
    let key = CacheKey {
        backend_ptr: file.backend_ptr,
        file_id: file.file_id,
        page_index: file_offset / USER_PAGE_SIZE as u64,
    };
    let mut pending = match page_cache::get_or_populate(key, |buf| {
        if file_offset < file.file_size {
            let avail = (file.file_size - file_offset).min(USER_PAGE_SIZE as u64) as usize;
            let open_file = crate::fs::vfs::pin_file(file.vfs_fd.0).map_err(|_| -5i64)?;
            let mut done = 0usize;
            while done < avail {
                let n = open_file
                    .read_at(file_offset + done as u64, &mut buf[done..avail])
                    .map_err(|_| -5i64)?;
                if n == 0 {
                    break;
                }
                done += n;
            }
        }
        Ok(())
    }) {
        Ok(pin) => Some(pin),
        Err(err) => {
            if err == -12 {
                log_oom_fault(pid, page);
            }
            return false;
        }
    };

    with_current_process_mut(|process| {
        let Some(vma) = covers_page(&process.lazy_vmas, page) else {
            return false;
        };
        if !file.matches_page(vma, page)
            || (enforce_vma_present && !vma.present)
            || (want_write && !vma.writable)
            || (want_exec && !vma.executable)
        {
            return false;
        }
        let flags = if vma.executable {
            PageFlags::empty()
        } else {
            PageFlags::NO_EXECUTE
        };
        install_file_frame(process, page, flags, &mut pending)
    }).unwrap_or(false)
}

fn install_file_frame(
    process: &mut Process,
    page: usize,
    flags: PageFlags,
    pending: &mut Option<page_cache::FramePin>,
) -> bool {
    let Some(mut space) = process.address_space_mut() else {
        return false;
    };
    let virt = VirtualAddress(page);
    if space.translate_user_page(virt).ok().flatten().is_some() {
        return true;
    }
    let frame = pending.as_ref().unwrap().address();
    if space.map_user_frame(virt, frame, flags).is_err() {
        return false;
    }
    drop(space);
    process.cached_pages.insert(page, pending.take().unwrap().into_mapping());
    true
}

#[cfg(feature = "boot-smoke-tests")]
pub(super) fn verify_file_frame_transfer(process: &mut Process) {
    let key = CacheKey { backend_ptr: 0, file_id: 0, page_index: 0 };
    let refs = page_cache::stats().shared_refs;
    let mut first = Some(page_cache::get_or_populate(key, |_| Ok(())).unwrap());
    let mut second = page_cache::pin_frame(first.as_ref().unwrap().address());
    assert!(second.is_some());
    let page = USER_MMAP_BASE;
    assert!(install_file_frame(process, page, PageFlags::NO_EXECUTE, &mut first));
    assert!(first.is_none());
    assert!(install_file_frame(process, page, PageFlags::NO_EXECUTE, &mut second));
    assert!(second.is_some());

    drop(second);
    assert_eq!(page_cache::stats().shared_refs, refs + 1);
    process.unmap_range(page, USER_PAGE_SIZE).unwrap();
    drop(process.take_retired_lazy());
    assert_eq!(page_cache::stats().shared_refs, refs);
    page_cache::invalidate_file(key.backend_ptr, key.file_id);
}

#[cfg(feature = "boot-smoke-tests")]
pub(super) fn verify_file_fault_snapshot(path: &str) {
    use crate::fs::vfs::{get_vfs, OpenFlags};

    let (fd, replacement) = {
        let mut vfs = get_vfs().unwrap();
        (vfs.open(path, OpenFlags::READ).unwrap(), vfs.open(path, OpenFlags::READ).unwrap())
    };
    let file = LazyFileSpec {
        vfs_fd: Arc::new(LazyVfsFd(fd)),
        file_offset: 0,
        file_size: 0,
        backend_ptr: 0,
        file_id: 0,
        shared: false,
    };
    let page = USER_MMAP_BASE + USER_PAGE_SIZE;
    let pending = file.snapshot_at(USER_PAGE_SIZE);
    let mut vma = LazyVma {
        start: USER_MMAP_BASE,
        end: page + USER_PAGE_SIZE,
        writable: false,
        executable: false,
        present: true,
        backing: LazyBacking::File(file),
    };
    assert!(!pending.matches_page(&vma, vma.start));
    vma.retarget_start(page);
    assert!(pending.matches_page(&vma, page));
    vma.backing = LazyBacking::File(LazyFileSpec {
        vfs_fd: Arc::new(LazyVfsFd(replacement)),
        ..pending.clone()
    });
    assert!(!pending.matches_page(&vma, page));
    assert!(get_vfs().unwrap().fstat(fd).is_ok());
    drop(pending);
    assert!(get_vfs().unwrap().fstat(fd).is_err());
}

fn fault_anon_page(
    pid: u64,
    page: usize,
    enforce_vma_present: bool,
    want_write: bool,
    want_exec: bool,
) -> bool {
    let Some(pmm) = get_pmm() else {
        return false;
    };
    let Some(frame) = pmm.alloc_frame_reclaim() else {
        log_oom_fault(pid, page);
        return false;
    };
    unsafe {
        core::ptr::write_bytes(
            crate::memory::vmm::phys_to_virt(frame.as_usize()) as *mut u8,
            0,
            USER_PAGE_SIZE,
        );
    }

    let mut installed_fresh = false;
    let ok = with_current_process_mut(|process| {
        let Some(vma) = covers_page(&process.lazy_vmas, page) else {
            return false;
        };
        if !matches!(vma.backing, LazyBacking::Anon)
            || (enforce_vma_present && !vma.present)
            || (want_write && !vma.writable)
            || (want_exec && !vma.executable)
        {
            return false;
        }
        let mut flags = PageFlags::empty();
        if vma.writable {
            flags |= PageFlags::WRITABLE;
        }
        if !vma.executable {
            flags |= PageFlags::NO_EXECUTE;
        }
        let Some(mut space) = process.address_space_mut() else {
            return false;
        };
        if space
            .translate_user_page(VirtualAddress(page))
            .ok()
            .flatten()
            .is_some()
        {
            return true;
        }
        if space
            .map_user_page_with_frame(VirtualAddress(page), frame, flags, true)
            .is_ok()
        {
            installed_fresh = true;
            true
        } else {
            false
        }
    })
    .unwrap_or(false);

    if !installed_fresh {
        pmm.free_frame(frame);
        if !ok {
            log_oom_fault(pid, page);
        }
    }
    ok
}

fn fault_page_into_current(page: usize, want_write: bool, want_exec: bool) -> bool {
    fault_page_into_current_inner(page, true, want_write, want_exec)
}

/// Handle a user-mode page fault when `cr2` lies inside a lazy VMA.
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
        let (start, end) = process.prepare_mmap_slot(
            requested_addr,
            length,
            false,
            fixed,
            &mut retired,
        )?;
        let mut backing = LazyFileSpec {
            vfs_fd: retained_fd,
            file_offset,
            file_size,
            backend_ptr,
            file_id,
            shared,
        };
        let vma = LazyVma {
            start,
            end,
            writable: false,
            executable,
            present,
            backing: LazyBacking::File(backing),
        };
        if process.lazy_vmas.try_reserve(1).is_err() {
            backing = match vma.backing {
                LazyBacking::File(s) => s,
                LazyBacking::Anon => unreachable!(),
            };
            retired.vfs_fds.push(backing.vfs_fd);
            return Err(ProcessError::OutOfMemory);
        }
        process.lazy_vmas.push(vma);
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

fn privatize_cached_page(page: usize) -> Result<(), ProcessError> {
    let source = with_current_process(|process| {
        process.cached_pages.get(&page).copied().map(|frame| {
            page_cache::pin_frame(frame).ok_or(ProcessError::InvalidMemoryRange)
        }).transpose()
    }).ok_or(ProcessError::NoCurrentProcess)??;
    let Some(source) = source else { return Ok(()); };

    #[cfg(feature = "boot-smoke-tests")]
    assert!(crate::sync::interrupts_enabled(), "file CoW preparation masks IRQs");
    let old = source.address();
    let pmm = get_pmm().ok_or(ProcessError::OutOfMemory)?;
    let frame = pmm.alloc_frame_reclaim().ok_or(ProcessError::OutOfMemory)?;
    unsafe {
        core::ptr::copy_nonoverlapping(
            phys_to_virt(old.as_usize()) as *const u8,
            phys_to_virt(frame.as_usize()) as *mut u8,
            USER_PAGE_SIZE,
        );
    }

    let result = with_current_process_mut(|process| {
        let private_file = covers_page(&process.lazy_vmas, page).is_some_and(|vma| {
            matches!(&vma.backing, LazyBacking::File(file) if !file.shared)
        });
        if !private_file || process.cached_pages.get(&page) != Some(&old) {
            return Err(ProcessError::InvalidMemoryRange);
        }
        process
            .address_space_mut()
            .ok_or(ProcessError::NoAddressSpace)?
            .replace_borrowed_page(VirtualAddress(page), old, frame)
            .map_err(|_| ProcessError::InvalidMemoryRange)?;
        process.cached_pages.remove(&page);
        Ok(())
    }).unwrap_or(Err(ProcessError::NoCurrentProcess));
    if result.is_ok() {
        page_cache::release_frame(old); // release the removed mapping's reference
    } else {
        pmm.free_frame(frame);
    }
    result
}

pub(crate) fn protect_current_range(
    start: usize,
    length: usize,
    writable: bool,
    executable: bool,
    present: bool,
) -> Result<(), ProcessError> {
    let end = vm_range_bounds(start, length, USER_PAGE_SIZE)?;
    // Materialize only overlapping file-backed lazy VMAs outside Process locks.
    let mut plan = with_current_process(|process| {
        process.check_shared_protection(start, end, writable, executable)?;
        let mut out = Vec::new();
        for vma in &process.lazy_vmas {
            let overlap = start.max(vma.start)..end.min(vma.end);
            if overlap.is_empty() || !matches!(vma.backing, LazyBacking::File(_)) {
                continue;
            }
            if vma.is_shared_file() && writable {
                return Err(ProcessError::InvalidMemoryRange);
            }
            out.try_reserve(1).map_err(|_| ProcessError::OutOfMemory)?;
            out.push(overlap);
        }
        Ok(out)
    })
    .ok_or(ProcessError::NoCurrentProcess)??;
    plan.sort_unstable_by_key(|range| range.start);
    let file_pages = || plan.iter().flat_map(|range| range.clone().step_by(USER_PAGE_SIZE));

    for page in file_pages() {
        // A PROT_NONE PTE still names a resident frame.
        let mapped = with_current_process(|process| {
            process
                .address_space()
                .and_then(|s| s.user_page_mapping(VirtualAddress(page)).ok().flatten())
                .is_some()
        })
        .unwrap_or(false);
        if !mapped && !fault_page_into_current_inner(page, false, false, false) {
            return Err(ProcessError::InvalidMemoryRange);
        }
        if writable {
            privatize_cached_page(page)?;
        }
    }

    let mut retired = RetiredLazy::default();
    let res = with_current_process_mut(|process| {
        if writable && (process.cached_pages.range(start..end).next().is_some()
            || process.lazy_vmas.iter().any(|vma| vma.is_shared_file() && vma.start < end && start < vma.end))
        {
            return Err(ProcessError::InvalidMemoryRange);
        }
        process.protect_range(start, length, writable, executable, present)?;
        if writable {
            // Retire only materialized file VMAs on writable transition; leave Anon VMAs intact.
            let mut file_ranges = core::mem::take(&mut process.lazy_vmas);
            let old = core::mem::take(&mut file_ranges);
            for vma in old {
                if !matches!(vma.backing, LazyBacking::File(_))
                    || vma.end <= start
                    || vma.start >= end
                {
                    file_ranges.push(vma);
                    continue;
                }
                if vma.start < start {
                    let mut left = vma.clone();
                    left.end = start;
                    file_ranges.push(left);
                }
                if vma.end > end {
                    let mut right = vma.clone();
                    right.retarget_start(end);
                    file_ranges.push(right);
                }
                vma.retire_into(&mut retired);
            }
            process.lazy_vmas = file_ranges;
        }
        Ok(())
    });
    drop(retired);
    res.ok_or(ProcessError::NoCurrentProcess)?
}
