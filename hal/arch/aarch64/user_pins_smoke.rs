//! Native hardware translation/ownership proof before any EL0 instruction
//! admission. The independent external fixture additionally executes real
//! CPU faults at EL0; both use this exact VM owner.
use super::{
    mmu::{translate, translated, Mmu, Probe, UserAccess},
    user_space::{UserAddressSpace, GUARD_START, USER_START},
};
use crate::{boot_frames::PAGE_SIZE, pmm_pool::PhysicalMemoryManager};
use alloc::sync::Arc;
use core::fmt::Write;

pub(super) fn run(
    pool: &PhysicalMemoryManager,
    kernel: &Mmu<'_>,
    hhdm: usize,
    uart: &mut impl Write,
) -> Option<()> {
    const A: usize = USER_START + 0x800000;
    const B: usize = A + 2 * PAGE_SIZE;
    let baseline = pool.available_memory();
    let mut a = unsafe { UserAddressSpace::new(pool, hhdm)? };
    let mut b = unsafe { UserAddressSpace::new(pool, hhdm)? };
    a.map_region(A..A + PAGE_SIZE, UserAccess::NoAccess, A, &[])?;
    let pa = a.page(A)?.0;
    let occupied_free = pool.available_memory();
    let mut value = [0u8; 1];
    if a.page(A)?.1 != UserAccess::NoAccess
        || a.map_region(A..A + PAGE_SIZE, UserAccess::ReadWrite, A, &[])
            .is_some()
        || a.copy_from_user(A, &mut value).is_some()
        || a.copy_to_user(A, b"x").is_some()
        || a.page(GUARD_START).is_some()
        || pool.available_memory() != occupied_free
    {
        return None;
    }
    if !unsafe {
        a.selected(kernel, || {
            translate(A, Probe::El0Read).is_none()
                && translate(A, Probe::El0Write).is_none()
                && translate(GUARD_START, Probe::El0Read).is_none()
        })?
    } {
        return None;
    }
    a.protect_region(A..A + PAGE_SIZE, UserAccess::ReadWrite)?;
    a.copy_to_user(A, b"z")?;
    a.protect_region(A..A + PAGE_SIZE, UserAccess::NoAccess)?;
    if a.page(A)? != (pa, UserAccess::NoAccess) || a.copy_from_user(A, &mut value).is_some() {
        return None;
    }
    a.protect_region(A..A + PAGE_SIZE, UserAccess::ReadOnly)?;
    a.copy_from_user(A, &mut value)?;
    if value != [b'z']
        || !unsafe {
            a.selected(kernel, || {
                translate(A, Probe::El0Read) == Some(pa) && translate(A, Probe::El0Write).is_none()
            })?
        }
    {
        return None;
    }
    a.protect_region(A..A + PAGE_SIZE, UserAccess::NoAccess)?;
    a.unmap_region(A..A + PAGE_SIZE)?;
    if a.page(A).is_some() {
        return None;
    }

    let preborrow = pool.available_memory();
    let owner = a.new_shared_page()?;
    let weak = Arc::downgrade(&owner);
    let frame = owner.frames()[0].as_usize();
    a.map_borrowed_page(B, &owner, 0, UserAccess::ReadWrite)?;
    b.map_borrowed_page(B, &owner, 0, UserAccess::ReadOnly)?;
    if Arc::strong_count(&owner) != 3
        || a.page(B)?.0 != frame
        || b.page(B)?.0 != frame
        || b.map_borrowed_page(B, &owner, 0, UserAccess::ReadOnly)
            .is_some()
        || Arc::strong_count(&owner) != 3
    {
        return None;
    }
    // A mapped owned prefix must not be changed before discovering a
    // later borrowed page whose admission ceiling forbids the transition.
    b.map_region(B - PAGE_SIZE..B, UserAccess::ReadOnly, B - PAGE_SIZE, b"q")?;
    if b.protect_region(B - PAGE_SIZE..B + PAGE_SIZE, UserAccess::ReadWrite)
        .is_some()
        || b.page(B - PAGE_SIZE)?.1 != UserAccess::ReadOnly
        || b.page(B)?.1 != UserAccess::ReadOnly
        || b.unmap_region(B - PAGE_SIZE..B + 2 * PAGE_SIZE).is_some()
        || b.page(B - PAGE_SIZE)?.1 != UserAccess::ReadOnly
        || b.page(B)?.1 != UserAccess::ReadOnly
    {
        return None;
    }
    b.unmap_region(B - PAGE_SIZE..B)?;
    a.copy_to_user(B, b"p")?;
    b.copy_from_user(B, &mut value)?;
    if value != [b'p']
        || b.copy_to_user(B, b"x").is_some()
        || b.protect_region(B..B + PAGE_SIZE, UserAccess::ReadWrite)
            .is_some()
        || a.protect_region(B..B + PAGE_SIZE, UserAccess::ReadExecute)
            .is_some()
    {
        return None;
    }
    drop(owner);
    if weak.strong_count() != 2 {
        return None;
    }
    b.protect_region(B..B + PAGE_SIZE, UserAccess::NoAccess)?;
    if !unsafe { b.selected(kernel, || translate(B, Probe::El0Read).is_none())? }
        || weak.strong_count() != 2
    {
        return None;
    }
    b.protect_region(B..B + PAGE_SIZE, UserAccess::ReadOnly)?;
    a.unmap_region(B..B + PAGE_SIZE)?;
    if weak.strong_count() != 1
        || !unsafe {
            b.selected(kernel, || {
                translate(B, Probe::El0Read) == Some(frame)
                    && translate(B, Probe::El0Write).is_none()
            })?
        }
    {
        return None;
    }
    // Destroy the final mapped root rather than explicitly unmapping it;
    // its private page-table owner must retire translations before dropping
    // the last external Arc.
    drop(b);
    if weak.upgrade().is_some() || pool.available_memory() != preborrow + PAGE_SIZE {
        return None;
    }
    drop(weak);
    drop(a);
    if pool.available_memory() != baseline {
        return None;
    }
    borrowed_oom(pool, hhdm)?;
    if pool.available_memory() != baseline {
        return None;
    }
    writeln!(uart, "[Green Tea] AArch64 borrowed map OOM: unpublished chain/pin rollback, mixed permission and hole preflight OK").ok()?;
    writeln!(uart,"[Green Tea] AArch64 nonpresent/borrowed: retained PA, guard absent, max access, final native pin reclaim OK").ok()
}

/// Five child-pool frames permit a root, shared owner and complete path, but
/// one additional retained frame forces a real failure inside the unpublished
/// table chain. No global-pool exhaustion or fake allocation failure.
fn borrowed_oom(pool: &PhysicalMemoryManager, hhdm: usize) -> Option<()> {
    let arena = pool.alloc_contiguous(6)?;
    let tested = (|| {
        let bitmap_va = hhdm.checked_add(arena.as_usize())?;
        if !translated(bitmap_va, arena.as_usize(), PAGE_SIZE, Probe::El1Write) {
            return None;
        }
        let bitmap = unsafe { core::slice::from_raw_parts_mut(bitmap_va as *mut u8, 1) };
        let child = PhysicalMemoryManager::new(
            arena.as_usize().checked_add(PAGE_SIZE)?,
            5 * PAGE_SIZE,
            bitmap,
        );
        let mut space = unsafe { UserAddressSpace::new(&child, hhdm)? };
        let owner = space.new_shared_page()?;
        let weak = Arc::downgrade(&owner);
        let before = child.available_memory();
        let hold = child.alloc_frame()?;
        let failed_limit = child.available_memory();
        if space
            .map_borrowed_page(USER_START, &owner, 0, UserAccess::ReadWrite)
            .is_some()
            || space.page(USER_START).is_some()
            || child.available_memory() != failed_limit
            || weak.strong_count() != 1
        {
            return None;
        }
        child.free_frame(hold);
        if child.available_memory() != before {
            return None;
        }
        space.map_borrowed_page(USER_START, &owner, 0, UserAccess::ReadWrite)?;
        if weak.strong_count() != 2 || child.available_memory() != 0 {
            return None;
        }
        space.unmap_region(USER_START..USER_START + PAGE_SIZE)?;
        if weak.strong_count() != 1 || child.available_memory() != before {
            return None;
        }
        drop(owner);
        drop(space);
        if weak.upgrade().is_some() {
            return None;
        }
        drop(weak);
        (child.available_memory() == 5 * PAGE_SIZE).then_some(())
    })();
    pool.free_contiguous(arena, 6);
    tested
}
