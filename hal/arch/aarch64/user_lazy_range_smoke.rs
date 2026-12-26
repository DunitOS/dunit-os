//! Native sparse range scalability and mixed owner transaction proof.
use super::{
    mmu::{translate, Mmu, Probe, UserAccess},
    user_space::{UserAddressSpace, GUARD_START, MAX_IMAGE_BYTES, USER_START},
};
use crate::{boot_frames::PAGE_SIZE, pmm_pool::PhysicalMemoryManager};
use alloc::sync::Arc;
use core::fmt::Write;

const BASE: usize = USER_START + 0x2000000; // 2 MiB aligned
const READ_ESR: u64 = 0x9200_0007;
const WRITE_ESR: u64 = READ_ESR | 0x40;
const EL0T: u64 = 0x340;

fn sparse(pool: &PhysicalMemoryManager, kernel: &Mmu<'_>, hhdm: usize) -> Option<()> {
    let baseline = pool.available_memory();
    let mut space = unsafe { UserAddressSpace::new(pool, hhdm)? };
    let before = pool.available_memory();
    let range = BASE..BASE + MAX_IMAGE_BYTES;
    let pages = MAX_IMAGE_BYTES / PAGE_SIZE;
    let last = range.end - PAGE_SIZE;
    let middle = BASE + MAX_IMAGE_BYTES / 2;
    space.reserve_lazy_region(range.clone(), UserAccess::ReadWrite)?;
    let reserved = pool.available_memory();
    // 32MiB at 2MiB alignment uses sixteen 4K leaf-table frames + two
    // upper table frames, not 8192 eager data frames.
    if pages != 8192 || before.checked_sub(reserved)? != 18 * PAGE_SIZE {
        return None;
    }
    for va in range.clone().step_by(PAGE_SIZE) {
        if space.reservation_access(va) != Some(UserAccess::ReadWrite) || space.page(va).is_some() {
            return None;
        }
    }
    if space.protect_region(range.clone(), UserAccess::NoAccess)? != pages
        || space.protect_region(range.clone(), UserAccess::NoAccess)? != 0
        || pool.available_memory() != reserved
        || !unsafe {
            space.selected(kernel, || {
                [BASE, middle, last].into_iter().all(|va| {
                    translate(va, Probe::El0Read).is_none()
                        && translate(va, Probe::El0Write).is_none()
                })
            })?
        }
    {
        return None;
    }
    for va in [BASE, middle, last] {
        if space.reservation_access(va) != Some(UserAccess::NoAccess)
            || space
                .resolve_lazy_fault(READ_ESR, EL0T, va as u64)
                .is_some()
            || space
                .resolve_lazy_fault(WRITE_ESR, EL0T, va as u64)
                .is_some()
        {
            return None;
        }
    }
    if pool.available_memory() != reserved {
        return None;
    }
    space.protect_region(BASE..BASE + PAGE_SIZE, UserAccess::ReadWrite)?;
    space.protect_region(last..last + PAGE_SIZE, UserAccess::ReadOnly)?;
    let first_pa = space.resolve_lazy_fault(WRITE_ESR, EL0T, BASE as u64)?;
    let last_pa = space.resolve_lazy_fault(READ_ESR, EL0T, last as u64)?;
    if pool.available_memory() != reserved.checked_sub(2 * PAGE_SIZE)? || first_pa == last_pa {
        return None;
    }
    space.copy_to_user(BASE, b"a")?;
    let mut byte = [1u8];
    space.copy_from_user(last, &mut byte)?;
    if byte != [0] {
        return None;
    }
    let sparse_free = pool.available_memory();
    // The first leaf already owned physical data. A later lazy leaf must
    // reject a whole-range RX request before changing that valid prefix.
    if space
        .protect_region(range.clone(), UserAccess::ReadExecute)
        .is_some()
        || space.page(BASE)? != (first_pa, UserAccess::ReadWrite)
        || space.reservation_access(middle) != Some(UserAccess::NoAccess)
        || space
            .protect_region(BASE..range.end + PAGE_SIZE, UserAccess::ReadOnly)
            .is_some()
        || space.page(BASE)? != (first_pa, UserAccess::ReadWrite)
        || space.unmap_region(BASE..range.end + PAGE_SIZE).is_some()
    {
        return None;
    }
    let changed = space.protect_region(range.clone(), UserAccess::ReadOnly)?;
    if changed != pages - 1
        || pool.available_memory() != sparse_free
        || space.reservation_access(middle) != Some(UserAccess::ReadOnly)
        || space.page(BASE)? != (first_pa, UserAccess::ReadOnly)
        || space.page(last)? != (last_pa, UserAccess::ReadOnly)
        || !unsafe {
            space.selected(kernel, || {
                translate(BASE, Probe::El0Read) == Some(first_pa)
                    && translate(BASE, Probe::El0Write).is_none()
                    && translate(middle, Probe::El0Read).is_none()
                    && translate(last, Probe::El0Read) == Some(last_pa)
            })?
        }
    {
        return None;
    }
    space.copy_from_user(BASE, &mut byte)?;
    if byte != [b'a'] {
        return None;
    }
    if space.unmap_region(range)? != pages || pool.available_memory() != before {
        return None;
    }
    drop(space);
    (pool.available_memory() == baseline).then_some(())
}

fn mixed(pool: &PhysicalMemoryManager, kernel: &Mmu<'_>, hhdm: usize) -> Option<()> {
    let baseline = pool.available_memory();
    let mut space = unsafe { UserAddressSpace::new(pool, hhdm)? };
    let va = |i: usize| BASE + i * PAGE_SIZE;
    let range = va(0)..va(5);
    space.map_region(va(0)..va(1), UserAccess::ReadOnly, va(0), b"x")?;
    space.reserve_lazy_region(va(1)..va(2), UserAccess::ReadOnly)?;
    space.map_region(va(4)..va(5), UserAccess::NoAccess, va(4), &[])?;
    let owner = space.new_shared_page()?;
    let weak = Arc::downgrade(&owner);
    // Deliberately insert pins out of order. An unrelated pin outside the
    // protected/unmapped span must survive the eventual batch retirement.
    space.map_borrowed_page(va(8), &owner, 0, UserAccess::ReadWrite)?;
    space.map_borrowed_page(va(3), &owner, 0, UserAccess::ReadWrite)?;
    space.map_borrowed_page(va(2), &owner, 0, UserAccess::ReadOnly)?;
    let backing = owner.frames()[0].as_usize();
    let owned = space.page(va(0))?.0;
    let retained = space.page(va(4))?.0;
    space.copy_to_user(va(3), b"p")?;
    let before = pool.available_memory();
    if Arc::strong_count(&owner) != 4
        || space
            .protect_region(range.clone(), UserAccess::ReadWrite)
            .is_some()
        || space.page(va(0))? != (owned, UserAccess::ReadOnly)
        || space.reservation_access(va(1)) != Some(UserAccess::ReadOnly)
        || space.protect_region(range.clone(), UserAccess::NoAccess)? != 4
        || pool.available_memory() != before
        || Arc::strong_count(&owner) != 4
        || space.reservation_access(va(1)) != Some(UserAccess::NoAccess)
        || space.page(va(2))? != (backing, UserAccess::NoAccess)
        || space
            .resolve_lazy_fault(READ_ESR, EL0T, va(1) as u64)
            .is_some()
        || space
            .resolve_lazy_fault(WRITE_ESR, EL0T, va(1) as u64)
            .is_some()
        || space
            .protect_region(range.clone(), UserAccess::ReadWrite)
            .is_some()
        || space.page(va(0))? != (owned, UserAccess::NoAccess)
        || space.reservation_access(va(1)) != Some(UserAccess::NoAccess)
        || space
            .protect_region(va(0)..va(6), UserAccess::ReadOnly)
            .is_some()
        || space.reservation_access(va(1)) != Some(UserAccess::NoAccess)
        || space
            .protect_region(GUARD_START..GUARD_START + PAGE_SIZE, UserAccess::ReadOnly)
            .is_some()
        || space.unmap_region(va(0)..va(6)).is_some()
    {
        return None;
    }
    if space.protect_region(range.clone(), UserAccess::ReadOnly)? != 5
        || pool.available_memory() != before
        || space.page(va(0))? != (owned, UserAccess::ReadOnly)
        || space.reservation_access(va(1)) != Some(UserAccess::ReadOnly)
        || space.page(va(2))? != (backing, UserAccess::ReadOnly)
        || space.page(va(3))? != (backing, UserAccess::ReadOnly)
        || space.page(va(4))? != (retained, UserAccess::ReadOnly)
    {
        return None;
    }
    let mut byte = [0u8];
    space.copy_from_user(va(0), &mut byte)?;
    if byte != [b'x'] {
        return None;
    }
    space.copy_from_user(va(2), &mut byte)?;
    if byte != [b'p'] {
        return None;
    }
    // Leave the restored lazy page frame-less when unmapping the mixed range.
    drop(owner);
    if weak.strong_count() != 3 {
        return None;
    }
    if space.unmap_region(range)? != 5
        || weak.strong_count() != 1
        || space.page(va(8))? != (backing, UserAccess::ReadWrite)
        || !unsafe {
            space.selected(kernel, || {
                translate(va(0), Probe::El0Read).is_none()
                    && translate(va(1), Probe::El0Read).is_none()
                    && translate(va(2), Probe::El0Read).is_none()
                    && translate(va(8), Probe::El0Read) == Some(backing)
                    && translate(va(8), Probe::El0Write) == Some(backing)
            })?
        }
    {
        return None;
    }
    space.copy_from_user(va(8), &mut byte)?;
    if byte != [b'p'] {
        return None;
    }
    drop(space);
    if weak.upgrade().is_some() || pool.available_memory() != baseline {
        return None;
    }
    drop(weak);
    Some(())
}

pub(super) fn run(
    pool: &PhysicalMemoryManager,
    kernel: &Mmu<'_>,
    hhdm: usize,
    uart: &mut impl Write,
) -> Option<()> {
    sparse(pool, kernel, hhdm)?;
    mixed(pool, kernel, hhdm)?;
    writeln!(uart,"[Green Tea] AArch64 sparse range: 8192 lazy pages, 18 tables, two touched frames; mixed protection/guard preflight, sorted pins and batch reclaim OK").ok()
}
