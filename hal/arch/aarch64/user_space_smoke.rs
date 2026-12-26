//! Hardware permission translation and root isolation. AT probes are real EL0
//! stage-1 permission checks issued at EL1, not executed userspace code.
use super::{
    mmu::{translate, Mmu, Probe, UserAccess},
    user_space::{
        UserAddressSpace, GUARD_START, MAX_IMAGE_BYTES, STACK_START, STACK_TOP, USER_END,
        USER_START,
    },
};
use crate::{
    boot_frames::PAGE_SIZE,
    elf_decoder::{Architecture, ElfDecoder, PF_W, PF_X},
    pmm_pool::PhysicalMemoryManager,
};
use core::fmt::Write;

pub(super) fn run(
    pool: &PhysicalMemoryManager,
    kernel: &Mmu<'_>,
    hhdm: usize,
    uart: &mut impl Write,
) -> Option<()> {
    let baseline = pool.available_memory();
    let mut a = unsafe { UserAddressSpace::new(pool, hhdm)? };
    let mut b = unsafe { UserAddressSpace::new(pool, hhdm)? };
    const CODE: usize = USER_START;
    const DATA: usize = CODE + PAGE_SIZE;
    const RO: usize = DATA + 2 * PAGE_SIZE;
    // A real AArch64 instruction word in an RX page; this probe does not run
    // it. User entry/exception return ownership is verified separately.
    let instruction = 0xd503201fu32.to_le_bytes(); // NOP
    a.map_region(CODE..DATA, UserAccess::ReadExecute, CODE, &instruction)?;
    a.map_region(DATA..RO, UserAccess::ReadWrite, DATA, &[])?;
    a.map_region(RO..RO + PAGE_SIZE, UserAccess::ReadOnly, RO, b"immutable")?;
    a.map_stack()?;
    b.map_region(
        DATA..DATA + PAGE_SIZE,
        UserAccess::ReadWrite,
        DATA,
        b"second-root",
    )?;
    if a.root() == b.root() || a.page(DATA)?.0 == b.page(DATA)?.0 {
        return None;
    }
    // Real cross-page copy + all-page preflight (partial write must not happen).
    let cross = DATA + PAGE_SIZE - 3;
    a.copy_to_user(cross, b"cross-page")?;
    let mut actual = [0; 10];
    a.copy_from_user(cross, &mut actual)?;
    if &actual != b"cross-page" {
        return None;
    }
    let before = pool.available_memory();
    let mut untouched = [0; 3];
    a.copy_from_user(RO - 3, &mut untouched)?;
    if a.copy_to_user(RO - 3, b"blocked").is_some()
        || a.copy_to_user(CODE, b"x").is_some()
        || a.copy_to_user(GUARD_START, b"x").is_some()
        || a.copy_to_user(USER_END - 1, b"xx").is_some()
        || a.copy_to_user(usize::MAX, b"x").is_some()
        || a.copy_from_user(super::early_uart::VA, &mut actual)
            .is_some()
        || a.map_region(
            GUARD_START..STACK_START,
            UserAccess::ReadWrite,
            GUARD_START,
            &[],
        )
        .is_some()
        || a.map_region(DATA..DATA + PAGE_SIZE, UserAccess::ReadWrite, DATA, &[])
            .is_some()
        || pool.available_memory() != before
    {
        return None;
    }
    let mut after = [0; 3];
    a.copy_from_user(RO - 3, &mut after)?;
    if before == 0 || untouched != after {
        return None;
    }
    let pa = a.page(DATA)?.0;
    let pb = b.page(DATA)?.0;
    let kernel_uart = translate(super::early_uart::VA, Probe::El1Write)?;
    let kernel_address = pool as *const PhysicalMemoryManager as usize;
    let kernel_phys = translate(kernel_address, Probe::El1Read)?;
    let check_a = unsafe {
        a.selected(kernel, || {
            translate(DATA, Probe::El0Write) == Some(pa)
                && translate(CODE, Probe::El0Read) == a.page(CODE).map(|p| p.0)
                && translate(CODE, Probe::El0Write).is_none()
                && translate(RO, Probe::El0Read) == a.page(RO).map(|p| p.0)
                && translate(RO, Probe::El0Write).is_none()
                && translate(STACK_TOP - 8, Probe::El0Write).is_some()
                && translate(GUARD_START, Probe::El0Read).is_none()
                && translate(super::early_uart::VA, Probe::El1Read).is_none()
                && translate(super::early_uart::VA, Probe::El0Read).is_none()
                && translate(kernel_address, Probe::El1Read) == Some(kernel_phys)
                && translate(kernel_address, Probe::El0Read).is_none()
        })?
    };
    let check_b = unsafe {
        b.selected(kernel, || {
            translate(DATA, Probe::El0Write) == Some(pb)
                && translate(CODE, Probe::El0Read).is_none()
                && translate(RO, Probe::El0Read).is_none()
                && translate(STACK_START, Probe::El0Read).is_none()
        })?
    };
    let restore_a = unsafe { a.selected(kernel, || translate(DATA, Probe::El0Read) == Some(pa))? };
    if !check_a
        || !check_b
        || !restore_a
        || translate(DATA, Probe::El0Read).is_some()
        || translate(super::early_uart::VA, Probe::El1Write) != Some(kernel_uart)
    {
        return None;
    }
    let roots = (a.root(), b.root());
    drop(a);
    drop(b);
    if pool.available_memory() != baseline {
        return None;
    }
    range_protection(pool, kernel, hhdm, uart)?;
    rollback_oom(pool, hhdm)?;
    if pool.available_memory() != baseline {
        return None;
    }
    writeln!(uart,
        "[Green Tea] AArch64 user roots: root-a={:#x} root-b={:#x} distinct PA={:#x}/{:#x}; W^X, guard, checked copy, isolation, destroy OK; OOM rollback OK",
        roots.0,roots.1,pa,pb).ok()
}

/// Native range permission changes on an inactive user root. Root selection
/// before/after each edit exercises the actual architectural TLB and page
/// permissions, not execution through a simulated mapping table.
fn range_protection(
    pool: &PhysicalMemoryManager,
    kernel: &Mmu<'_>,
    hhdm: usize,
    uart: &mut impl Write,
) -> Option<()> {
    const A: usize = USER_START + 0x400000;
    const B: usize = A + PAGE_SIZE;
    const END: usize = B + PAGE_SIZE;
    let baseline = pool.available_memory();
    let mut space = unsafe { UserAddressSpace::new(pool, hhdm)? };
    space.map_region(A..END, UserAccess::ReadWrite, A, b"first")?;
    space.copy_to_user(B, b"second")?;
    let pa = space.page(A)?.0;
    let pb = space.page(B)?.0;
    let writable = unsafe {
        space.selected(kernel, || {
            translate(A, Probe::El0Write) == Some(pa) && translate(B, Probe::El0Write) == Some(pb)
        })?
    };
    if !writable {
        return None;
    }
    let mapped_free = pool.available_memory();
    if space.protect_region(A..END, UserAccess::ReadOnly)? != 2 {
        return None;
    }
    let readonly = unsafe {
        space.selected(kernel, || {
            translate(A, Probe::El0Read) == Some(pa)
                && translate(B, Probe::El0Read) == Some(pb)
                && translate(A, Probe::El0Write).is_none()
                && translate(B, Probe::El0Write).is_none()
        })?
    };
    if !readonly
        || space
            .protect_region(A..END + PAGE_SIZE, UserAccess::ReadWrite)
            .is_some()
        || space.unmap_region(A..END + PAGE_SIZE).is_some()
        || space.page(A)? != (pa, UserAccess::ReadOnly)
        || space.page(B)? != (pb, UserAccess::ReadOnly)
        || pool.available_memory() != mapped_free
    {
        return None;
    }
    if !unsafe {
        space.selected(kernel, || {
            translate(A, Probe::El0Write).is_none()
                && translate(B, Probe::El0Write).is_none()
                && translate(A, Probe::El0Read) == Some(pa)
                && translate(B, Probe::El0Read) == Some(pb)
        })?
    } {
        return None;
    }
    if space.protect_region(A..END, UserAccess::ReadExecute)? != 2
        || space.protect_region(A..END, UserAccess::ReadExecute)? != 0
        || space
            .protect_region(GUARD_START..STACK_START, UserAccess::ReadWrite)
            .is_some()
        || space.page(A)? != (pa, UserAccess::ReadExecute)
        || space.page(B)? != (pb, UserAccess::ReadExecute)
    {
        return None;
    }
    let rx = unsafe {
        space.selected(kernel, || {
            translate(A, Probe::El0Read) == Some(pa)
                && translate(B, Probe::El0Read) == Some(pb)
                && translate(A, Probe::El0Write).is_none()
                && translate(B, Probe::El0Write).is_none()
        })?
    };
    let mut data = [0; 6];
    space.copy_from_user(B, &mut data)?;
    if !rx
        || &data != b"second"
        || space.protect_region(A..B, UserAccess::ReadWrite)? != 1
        || space.copy_to_user(B - 2, b"denied").is_some()
    {
        return None;
    }
    let restored = unsafe {
        space.selected(kernel, || {
            translate(A, Probe::El0Write) == Some(pa) && translate(B, Probe::El0Write).is_none()
        })?
    };
    space.copy_from_user(B, &mut data)?;
    let mut prefix = [0xff; 2];
    space.copy_from_user(B - 2, &mut prefix)?;
    if prefix != [0, 0] {
        return None;
    }
    if !restored
        || &data != b"second"
        || pool.available_memory() != mapped_free
        || space.unmap_region(A..END)? != 2
        || space.unmap_region(A..END).is_some()
    {
        return None;
    }
    let gone = unsafe {
        space.selected(kernel, || {
            translate(A, Probe::El0Read).is_none() && translate(B, Probe::El0Read).is_none()
        })?
    };
    if !gone {
        return None;
    }
    let root = space.root();
    drop(space);
    if pool.available_memory() != baseline {
        return None;
    }
    writeln!(uart,"[Green Tea] AArch64 range protect: root={:#x} RW->RO->RX->RW; mixed preflight, TLB/unmap and reclaim OK",root).ok()
}

/// Force two genuine allocator failures using an exclusively reserved six-page
/// region: one metadata page and five data frames. The first case OOMs inside
/// a missing table chain, the second after publishing the first region page.
fn rollback_oom(pool: &PhysicalMemoryManager, hhdm: usize) -> Option<()> {
    let arena = pool.alloc_contiguous(6)?;
    let tested = (|| {
        let bitmap_va = hhdm.checked_add(arena.0)?;
        if !super::mmu::translated(bitmap_va, arena.0, PAGE_SIZE, Probe::El1Write) {
            return None;
        }
        // The entire arena remains exclusively reserved by the parent until
        // the child bitmap, user root and temporary test allocations drop.
        let bitmap = unsafe { core::slice::from_raw_parts_mut(bitmap_va as *mut u8, 1) };
        let child =
            PhysicalMemoryManager::new(arena.0.checked_add(PAGE_SIZE)?, 5 * PAGE_SIZE, bitmap);
        let mut space = unsafe { UserAddressSpace::new(&child, hhdm)? };
        let baseline = child.available_memory();
        let hold = child.alloc_frame()?;
        let limit = child.available_memory();
        if space
            .map_region(
                USER_START..USER_START + PAGE_SIZE,
                UserAccess::ReadWrite,
                USER_START,
                &[],
            )
            .is_some()
            || child.available_memory() != limit
            || space.page(USER_START).is_some()
        {
            return None;
        }
        child.free_frame(hold);
        if space
            .map_region(
                USER_START..USER_START + 2 * PAGE_SIZE,
                UserAccess::ReadWrite,
                USER_START,
                &[],
            )
            .is_some()
            || child.available_memory() != baseline
            || space.page(USER_START).is_some()
            || space.page(USER_START + PAGE_SIZE).is_some()
        {
            return None;
        }
        drop(space);
        (child.available_memory() == 5 * PAGE_SIZE).then_some(())
    })();
    pool.free_contiguous(arena, 6);
    tested
}

/// Map and verify one architecture-native ELF from a validated boot archive.
/// Archive bytes are inspection input, not authorization to execute a file.
pub(super) fn verify_elf(
    data: &[u8],
    pool: &PhysicalMemoryManager,
    kernel: &Mmu<'_>,
    hhdm: usize,
) -> Option<()> {
    let baseline = pool.available_memory();
    let plan = ElfDecoder::parse(data, Architecture::Aarch64)
        .ok()?
        .bounded_static_plan(
            USER_START..USER_END,
            STACK_START..STACK_TOP,
            MAX_IMAGE_BYTES,
        )
        .ok()?;
    let mut space = unsafe { UserAddressSpace::load_static(pool, hhdm, &plan)? };
    for result in plan.segments() {
        let segment = result.ok()?;
        let expected = if segment.flags & PF_X != 0 {
            UserAccess::ReadExecute
        } else if segment.flags & PF_W != 0 {
            UserAccess::ReadWrite
        } else {
            UserAccess::ReadOnly
        };
        let mut scratch = [0u8; 256];
        for (i, chunk) in segment.bytes.chunks(scratch.len()).enumerate() {
            space.copy_from_user(segment.start + i * 256, &mut scratch[..chunk.len()])?;
            if &scratch[..chunk.len()] != chunk {
                return None;
            }
        }
        let mut remaining = segment.memory_size.checked_sub(segment.bytes.len())?;
        let mut va = segment.start.checked_add(segment.bytes.len())?;
        while remaining != 0 {
            let n = remaining.min(scratch.len());
            space.copy_from_user(va, &mut scratch[..n])?;
            if scratch[..n].iter().any(|b| *b != 0) {
                return None;
            }
            va += n;
            remaining -= n;
        }
        for page in segment.pages.step_by(PAGE_SIZE) {
            if space.page(page)?.1 != expected {
                return None;
            }
        }
        if expected != UserAccess::ReadWrite && space.copy_to_user(segment.start, b"x").is_some() {
            return None;
        }
    }
    let hardware = unsafe {
        space.selected(kernel, || {
            if translate(GUARD_START, Probe::El0Read).is_some()
                || translate(STACK_TOP - 8, Probe::El0Write).is_none()
                || translate(super::early_uart::VA, Probe::El1Read).is_some()
            {
                return false;
            }
            for result in plan.segments() {
                let Ok(segment) = result else {
                    return false;
                };
                for page in segment.pages.step_by(PAGE_SIZE) {
                    let Some((pa, acc)) = space.page(page) else {
                        return false;
                    };
                    if translate(page, Probe::El0Read) != Some(pa)
                        || (translate(page, Probe::El0Write) == Some(pa))
                            != (acc == UserAccess::ReadWrite)
                    {
                        return false;
                    }
                }
            }
            true
        })?
    };
    if !hardware {
        return None;
    }
    drop(space);
    (pool.available_memory() == baseline).then_some(())
}
