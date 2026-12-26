//! Private demand-zero mechanism proof. Native AT + real bounded PMM proof
//! runs by default; optional external ELF executes actual resumable EL0 faults.
use super::{
    mmu::{translate, translated, Mmu, Probe, UserAccess},
    user_space::{UserAddressSpace, GUARD_START, STACK_START, USER_START},
};
use crate::{boot_frames::PAGE_SIZE, pmm_pool::PhysicalMemoryManager};
use core::fmt::Write;

// Synthetic register values are used only for the pre-entry native ownership
// proof. The external fixture passes actual saved ESR/SPSR/FAR from hardware.
const TEST_READ_ESR: u64 = 0x9200_0007;
const TEST_WRITE_ESR: u64 = TEST_READ_ESR | 0x40;
const TEST_EL0T: u64 = 0x340;
const VA: usize = USER_START + 0x800000;

pub(super) fn run_native(
    pool: &PhysicalMemoryManager,
    kernel: &Mmu<'_>,
    hhdm: usize,
    uart: &mut impl Write,
) -> Option<()> {
    let baseline = pool.available_memory();
    let mut a = unsafe { UserAddressSpace::new(pool, hhdm)? };
    let mut b = unsafe { UserAddressSpace::new(pool, hhdm)? };
    let before_tables = pool.available_memory();
    let range = VA..VA + 2 * PAGE_SIZE;
    a.reserve_lazy_region(range.clone(), UserAccess::ReadWrite)?;
    b.reserve_lazy_region(VA..VA + PAGE_SIZE, UserAccess::ReadOnly)?;
    // Two distinct roots allocate three table frames each and no data frames.
    if pool.available_memory() != before_tables.checked_sub(6 * PAGE_SIZE)?
        || a.page(VA).is_some()
        || a.reservation_access(VA + 11) != Some(UserAccess::ReadWrite)
        || b.reservation_access(VA) != Some(UserAccess::ReadOnly)
        || a.copy_to_user(VA, b"x").is_some()
        || a.copy_from_user(VA, &mut [0u8]).is_some()
        || a.map_region(VA..VA + PAGE_SIZE, UserAccess::ReadWrite, VA, &[])
            .is_some()
        || a.reserve_lazy_region(VA..VA + PAGE_SIZE, UserAccess::ReadOnly)
            .is_some()
        || a.reserve_lazy_region(GUARD_START..GUARD_START + PAGE_SIZE, UserAccess::ReadWrite)
            .is_some()
        || a.reserve_lazy_region(STACK_START..STACK_START + PAGE_SIZE, UserAccess::ReadWrite)
            .is_some()
        || a.reserve_lazy_region(
            VA + 3 * PAGE_SIZE..VA + 4 * PAGE_SIZE,
            UserAccess::ReadExecute,
        )
        .is_some()
        || a.reserve_lazy_region(VA + 3 * PAGE_SIZE..VA + 4 * PAGE_SIZE, UserAccess::NoAccess)
            .is_some()
        || !unsafe {
            a.selected(kernel, || {
                translate(VA, Probe::El0Read).is_none() && translate(VA, Probe::El0Write).is_none()
            })?
        }
    {
        return None;
    }
    let reserved_free = pool.available_memory();
    if a.resolve_lazy_fault(TEST_READ_ESR, TEST_EL0T, GUARD_START as u64)
        .is_some()
        || b.resolve_lazy_fault(TEST_WRITE_ESR, TEST_EL0T, VA as u64)
            .is_some()
        || a.resolve_lazy_fault(TEST_READ_ESR ^ (4 << 26), TEST_EL0T, VA as u64)
            .is_some()
        || a.resolve_lazy_fault((TEST_READ_ESR & !0x3f) | 0xf, TEST_EL0T, VA as u64)
            .is_some()
        || a.reservation_access(VA) != Some(UserAccess::ReadWrite)
        || b.reservation_access(VA) != Some(UserAccess::ReadOnly)
        || pool.available_memory() != reserved_free
    {
        return None;
    }
    let pa = a.resolve_lazy_fault(TEST_WRITE_ESR, TEST_EL0T, (VA + 11) as u64)?;
    let pb = b.resolve_lazy_fault(TEST_READ_ESR, TEST_EL0T, VA as u64)?;
    let mut zero = [1u8; 17];
    a.copy_from_user(VA, &mut zero)?;
    if pa == pb
        || zero != [0; 17]
        || pool.available_memory() != reserved_free.checked_sub(2 * PAGE_SIZE)?
        || a.page(VA)? != (pa, UserAccess::ReadWrite)
        || b.page(VA)? != (pb, UserAccess::ReadOnly)
        || a.reservation_access(VA).is_some()
        || a.resolve_lazy_fault(TEST_READ_ESR, TEST_EL0T, VA as u64)
            .is_some()
        || !unsafe {
            a.selected(kernel, || {
                translate(VA, Probe::El0Read) == Some(pa)
                    && translate(VA, Probe::El0Write) == Some(pa)
            })?
        }
        || !unsafe {
            b.selected(kernel, || {
                translate(VA, Probe::El0Read) == Some(pb)
                    && translate(VA, Probe::El0Write).is_none()
            })?
        }
    {
        return None;
    }
    a.copy_to_user(VA, b"m")?;
    b.copy_from_user(VA, &mut zero[..1])?;
    if zero[0] != 0
        || a.protect_region(range.clone(), UserAccess::ReadExecute)
            .is_some()
        || a.page(VA)?.1 != UserAccess::ReadWrite
        || a.reservation_access(VA + PAGE_SIZE) != Some(UserAccess::ReadWrite)
        || a.unmap_region(VA..VA + 3 * PAGE_SIZE).is_some()
        || a.reservation_access(VA + PAGE_SIZE) != Some(UserAccess::ReadWrite)
    {
        return None;
    }
    a.unmap_region(range)?; // mixed backed and frame-less retirement
    drop(a);
    // Leave a frame-less reservation in the second root at destruction.
    b.reserve_lazy_region(VA + PAGE_SIZE..VA + 2 * PAGE_SIZE, UserAccess::ReadOnly)?;
    drop(b);
    if pool.available_memory() != baseline {
        return None;
    }
    oom_proof(pool, hhdm)?;
    if pool.available_memory() != baseline {
        return None;
    }
    writeln!(uart,"[Green Tea] AArch64 demand-zero: frame-less reserve, AT faults, two-root zero/isolation, mixed retirement, allocation OOM rollback OK").ok()
}

/// Actual PMM exhaustion without starving unrelated boot resources. A
/// reservation crossing a 2 MiB boundary fails after publishing its first
/// leaf, and rollback frees that prefix. One reservation then occupies the
/// available table frames; resolution OOM leaves it intact for inspection.
fn oom_proof(pool: &PhysicalMemoryManager, hhdm: usize) -> Option<()> {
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
        let hold = child.alloc_frame()?;
        let before = child.available_memory();
        let boundary = USER_START + 0x20_0000 - PAGE_SIZE;
        if before != 3 * PAGE_SIZE
            || space
                .reserve_lazy_region(boundary..boundary + 2 * PAGE_SIZE, UserAccess::ReadWrite)
                .is_some()
            || space.reservation_access(boundary).is_some()
            || space.reservation_access(boundary + PAGE_SIZE).is_some()
            || child.available_memory() != before
        {
            return None;
        }
        space.reserve_lazy_region(boundary..boundary + PAGE_SIZE, UserAccess::ReadWrite)?;
        if child.available_memory() != 0
            || space
                .resolve_lazy_fault(TEST_WRITE_ESR, TEST_EL0T, boundary as u64)
                .is_some()
            || space.reservation_access(boundary) != Some(UserAccess::ReadWrite)
            || space.page(boundary).is_some()
            || child.available_memory() != 0
        {
            return None;
        }
        child.free_frame(hold);
        space.resolve_lazy_fault(TEST_READ_ESR, TEST_EL0T, boundary as u64)?;
        let mut byte = [1u8];
        space.copy_from_user(boundary, &mut byte)?;
        if byte != [0] || child.available_memory() != 0 {
            return None;
        }
        drop(space);
        (child.available_memory() == 5 * PAGE_SIZE).then_some(())
    })();
    pool.free_contiguous(arena, 6);
    tested
}

#[cfg(feature = "arm-el0-probe")]
mod actual {
    use super::super::{
        early_irq::Watchdog,
        lazy_fault::{lower_translation_fault, FaultAccess},
        user_space::{MAX_IMAGE_BYTES, STACK_TOP, USER_END},
    };
    use super::*;
    use crate::{
        arch::vectors::{self, ExceptionFrame, TrapKind},
        elf_decoder::{Architecture, ElfDecoder, StaticImagePlan},
        native_call::{numbers::Syscall, CallSite},
    };

    #[derive(Clone, Copy)]
    enum Trial {
        Read,
        Write,
        DeniedWrite,
        Guard,
        BackedNone,
        Hole,
        OutOfMemory,
        ProtectedNone,
        RestoredRead,
        RestoredWrite,
        DowngradedWrite,
    }

    struct HeldFrames<'a> {
        pool: &'a PhysicalMemoryManager,
        frames: [Option<crate::pmm_pool::PhysicalAddress>; 64],
    }
    impl<'a> HeldFrames<'a> {
        fn exhaust(pool: &'a PhysicalMemoryManager) -> Option<Self> {
            // Caller supplies an expressly bounded private child pool. An
            // accidental global/large pool use must never consume its RAM.
            if pool.available_memory() > 64 * PAGE_SIZE {
                return None;
            }
            let mut held = Self {
                pool,
                frames: [None; 64],
            };
            for slot in &mut held.frames {
                *slot = pool.alloc_frame();
                if slot.is_none() {
                    break;
                }
            }
            (pool.available_memory() == 0).then_some(held)
        }
    }
    impl Drop for HeldFrames<'_> {
        fn drop(&mut self) {
            for frame in self.frames.iter().flatten() {
                self.pool.free_frame(*frame);
            }
        }
    }

    /// Each trial owns its actual ELF, root and single bounded execution
    /// scope. Resolve one verified lower fault and resume *the same frame*
    /// with the common Returned ticket held through fault validation.
    fn trial(
        plan: &StaticImagePlan<'_>,
        pool: &PhysicalMemoryManager,
        kernel: &Mmu<'_>,
        hhdm: usize,
        kind: Trial,
    ) -> Option<()> {
        let baseline = pool.available_memory();
        let mut lifecycle = vectors::PrivateExecution::acquire()?;
        let mut space = unsafe { UserAddressSpace::load_static(pool, hhdm, plan)? };
        let (target, mode, byte, expected_resolution) = match kind {
            Trial::Read => {
                space.reserve_lazy_region(VA..VA + PAGE_SIZE, UserAccess::ReadOnly)?;
                (VA + 17, 0, 0, Some(UserAccess::ReadOnly))
            }
            Trial::Write => {
                space.reserve_lazy_region(VA..VA + PAGE_SIZE, UserAccess::ReadWrite)?;
                (VA + 23, 1, 0x5a, Some(UserAccess::ReadWrite))
            }
            Trial::DeniedWrite => {
                space.reserve_lazy_region(VA..VA + PAGE_SIZE, UserAccess::ReadOnly)?;
                (VA, 1, 0x55, None)
            }
            Trial::Guard => (GUARD_START, 0, 0, None),
            Trial::BackedNone => {
                space.map_region(VA..VA + PAGE_SIZE, UserAccess::NoAccess, VA, &[])?;
                (VA, 0, 0, None)
            }
            Trial::Hole => (VA, 0, 0, None),
            Trial::OutOfMemory => {
                space.reserve_lazy_region(VA..VA + PAGE_SIZE, UserAccess::ReadWrite)?;
                (VA + 7, 1, 0x33, None)
            }
            Trial::ProtectedNone
            | Trial::RestoredRead
            | Trial::RestoredWrite
            | Trial::DowngradedWrite => {
                let range = VA..VA + PAGE_SIZE;
                space.reserve_lazy_region(range.clone(), UserAccess::ReadWrite)?;
                let before_protect = pool.available_memory();
                // No frame may materialize during permission transitions.
                space.protect_region(range.clone(), UserAccess::NoAccess)?;
                let (permission, mode, byte, expected) = match kind {
                    Trial::ProtectedNone => (UserAccess::NoAccess, 0, 0, None),
                    Trial::RestoredRead => (UserAccess::ReadOnly, 0, 0, Some(UserAccess::ReadOnly)),
                    Trial::RestoredWrite => {
                        (UserAccess::ReadWrite, 1, 0x6a, Some(UserAccess::ReadWrite))
                    }
                    Trial::DowngradedWrite => (UserAccess::ReadOnly, 1, 0x55, None),
                    _ => return None,
                };
                space.protect_region(range, permission)?;
                if space.reservation_access(VA) != Some(permission)
                    || space.page(VA).is_some()
                    || pool.available_memory() != before_protect
                {
                    return None;
                }
                (VA + 9, mode, byte, expected)
            }
        };
        let held = if matches!(kind, Trial::OutOfMemory) {
            Some(HeldFrames::exhaust(pool)?)
        } else {
            None
        };
        let prior_reservation = space.reservation_access(target);
        let prior_page = space.page(target);
        let before_fault = pool.available_memory();
        let mut frame = ExceptionFrame::new_user(
            plan.entry(),
            STACK_TOP,
            [target as u64, mode, byte, 0, 0, 0],
        );
        let watchdog = Watchdog::arm()?;
        let mut execution = lifecycle.scope();
        let trap = unsafe {
            vectors::run_el0_owned(&mut execution, &mut frame, space.root(), kernel.root())?
        };
        if trap == TrapKind::Irq {
            watchdog.consume_irq(&mut frame)?;
            return None;
        }
        let want = if mode == 0 {
            FaultAccess::Read
        } else {
            FaultAccess::Write
        };
        if trap != TrapKind::Sync
            || lower_translation_fault(frame.esr, frame.spsr, frame.far) != Some((target, want))
            || space.page(frame.elr as usize)?.1 != UserAccess::ReadExecute
            || space.page((frame.sp_el0 as usize).checked_sub(1)?)?.1 != UserAccess::ReadWrite
        {
            return None;
        }
        let fault_pc = frame.elr;
        let resolution = space.resolve_lazy_fault(frame.esr, frame.spsr, frame.far);
        match expected_resolution {
            Some(access) => {
                let phys = resolution?;
                let mut zero = [1u8; 32];
                space.copy_from_user(VA, &mut zero)?;
                if zero != [0; 32]
                    || frame.elr != fault_pc
                    || space.page(target)? != (phys, access)
                    || space.reservation_access(target).is_some()
                    || pool.available_memory() != before_fault.checked_sub(PAGE_SIZE)?
                {
                    return None;
                }
                // No ELR increment, no fake syscall result or instruction
                // emulation: execute the actual faulting instruction again.
                let trap = unsafe {
                    vectors::run_el0_owned(&mut execution, &mut frame, space.root(), kernel.root())?
                };
                if trap == TrapKind::Irq {
                    watchdog.consume_irq(&mut frame)?;
                    return None;
                }
                let site =
                    CallSite::arm_svc(frame.esr, frame.spsr, frame.elr, frame.sp_el0, &frame.x)?;
                let expected_exit = if mode == 0 { 45 } else { 46 };
                if trap != TrapKind::Sync
                    || site.call.decode() != Some(Syscall::Exit)
                    || site.call.args()[0] != expected_exit
                    || frame.elr == fault_pc
                {
                    return None;
                }
                let mut actual = [0xffu8];
                space.copy_from_user(target, &mut actual)?;
                if actual[0] != byte as u8 || space.page(target)? != (phys, access) {
                    return None;
                }
            }
            None => {
                if resolution.is_some()
                    || space.reservation_access(target) != prior_reservation
                    || space.page(target) != prior_page
                    || pool.available_memory() != before_fault
                {
                    return None;
                }
                // Explicitly terminate denied/unowned faults, never retry.
            }
        }
        drop(execution);
        drop(watchdog);
        drop(held);
        drop(space);
        if pool.available_memory() != baseline {
            return None;
        }
        let report = lifecycle.finish_cleanup()?;
        if expected_resolution.is_some() {
            (report.returns == 2 && report.resumes == 1).then_some(())
        } else {
            (report.returns == 1 && report.resumes == 0).then_some(())
        }
    }

    fn actual_oom(
        plan: &StaticImagePlan<'_>,
        pool: &PhysicalMemoryManager,
        kernel: &Mmu<'_>,
        hhdm: usize,
    ) -> Option<()> {
        const FRAMES: usize = 64;
        let baseline = pool.available_memory();
        let arena = pool.alloc_contiguous(FRAMES + 1)?;
        let tested = (|| {
            let bitmap_va = hhdm.checked_add(arena.as_usize())?;
            if !translated(bitmap_va, arena.as_usize(), PAGE_SIZE, Probe::El1Write) {
                return None;
            }
            let bitmap =
                unsafe { core::slice::from_raw_parts_mut(bitmap_va as *mut u8, FRAMES / 8) };
            let child = PhysicalMemoryManager::new(
                arena.as_usize().checked_add(PAGE_SIZE)?,
                FRAMES * PAGE_SIZE,
                bitmap,
            );
            trial(plan, &child, kernel, hhdm, Trial::OutOfMemory)?;
            (child.available_memory() == FRAMES * PAGE_SIZE).then_some(())
        })();
        pool.free_contiguous(arena, FRAMES + 1);
        tested?;
        (pool.available_memory() == baseline).then_some(())
    }
    pub(super) fn run_range(
        data: &[u8],
        pool: &PhysicalMemoryManager,
        kernel: &Mmu<'_>,
        hhdm: usize,
        uart: &mut impl Write,
    ) -> Option<()> {
        let plan = ElfDecoder::parse(data, Architecture::Aarch64)
            .ok()?
            .bounded_static_plan(
                USER_START..USER_END,
                STACK_START..STACK_TOP,
                MAX_IMAGE_BYTES,
            )
            .ok()?;
        for kind in [
            Trial::ProtectedNone,
            Trial::RestoredRead,
            Trial::RestoredWrite,
            Trial::DowngradedWrite,
        ] {
            trial(&plan, pool, kernel, hhdm, kind)?;
        }
        writeln!(uart,"[Green Tea] ARM EL0 lazy range protection: actual inaccessible/RO-write faults terminated; frame-less RO/RW restoration and same-PC first touch OK").ok()
    }
    pub(super) fn run(
        data: &[u8],
        pool: &PhysicalMemoryManager,
        kernel: &Mmu<'_>,
        hhdm: usize,
        uart: &mut impl Write,
    ) -> Option<()> {
        let plan = ElfDecoder::parse(data, Architecture::Aarch64)
            .ok()?
            .bounded_static_plan(
                USER_START..USER_END,
                STACK_START..STACK_TOP,
                MAX_IMAGE_BYTES,
            )
            .ok()?;
        for kind in [
            Trial::Read,
            Trial::Write,
            Trial::DeniedWrite,
            Trial::Guard,
            Trial::BackedNone,
            Trial::Hole,
        ] {
            trial(&plan, pool, kernel, hhdm, kind)?;
        }
        actual_oom(&plan, pool, kernel, hhdm)?;
        writeln!(uart,"[Green Tea] ARM EL0 demand-zero OOM: real guest store fault, exhausted child PMM, unchanged reservation, no resume, exact reclaim OK").ok()?;
        writeln!(uart,"[Green Tea] ARM EL0 demand-zero: actual read/write translation faults resolved, same PC resumed, zero/readback, unauthorized faults terminated, lifecycle and PMM reclaimed OK").ok()
    }
}

#[cfg(feature = "arm-el0-probe")]
pub(super) fn run_el0(
    data: &[u8],
    pool: &PhysicalMemoryManager,
    kernel: &Mmu<'_>,
    hhdm: usize,
    uart: &mut impl Write,
) -> Option<()> {
    actual::run(data, pool, kernel, hhdm, uart)
}

#[cfg(feature = "arm-el0-probe")]
pub(super) fn run_range_el0(
    data: &[u8],
    pool: &PhysicalMemoryManager,
    kernel: &Mmu<'_>,
    hhdm: usize,
    uart: &mut impl Write,
) -> Option<()> {
    actual::run_range(data, pool, kernel, hhdm, uart)
}
