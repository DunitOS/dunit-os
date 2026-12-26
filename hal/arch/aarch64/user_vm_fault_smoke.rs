//! Private, external ELF fixture only. Real EL0 access exceptions and
//! shared-owner lifetime under the existing bounded ERET/watchdog path.
use super::{
    early_irq::Watchdog,
    mmu::{Mmu, UserAccess},
    user_space::{
        UserAddressSpace, GUARD_START, MAX_IMAGE_BYTES, STACK_START, STACK_TOP, USER_END,
        USER_START,
    },
};
use crate::boot_frames::PAGE_SIZE;
use crate::{
    arch::vectors::{self, ExceptionFrame, TrapKind},
    elf_decoder::{Architecture, ElfDecoder, StaticImagePlan},
    native_call::{numbers::Syscall, CallSite},
    pmm_pool::PhysicalMemoryManager,
};
use alloc::sync::Arc;
use core::fmt::Write;

#[derive(Clone, Copy)]
enum Outcome {
    Read(u8),
    Write(u8),
    TranslationFault,
    WriteTranslationFault,
    WritePermissionFault,
}

fn access(
    space: &UserAddressSpace<'_>,
    kernel: &Mmu<'_>,
    entry: usize,
    target: usize,
    outcome: Outcome,
) -> Option<()> {
    if space.page(entry)?.1 != UserAccess::ReadExecute
        || space.page(STACK_TOP - 1)?.1 != UserAccess::ReadWrite
    {
        return None;
    }
    let (mode, byte) = match outcome {
        Outcome::Read(expected) => (0, expected),
        Outcome::Write(value) => (1, value),
        Outcome::TranslationFault => (0, 0),
        Outcome::WriteTranslationFault | Outcome::WritePermissionFault => (1, 0x33),
    };
    let mut frame = ExceptionFrame::new_user(
        entry,
        STACK_TOP,
        [target as u64, mode, byte as u64, 0, 0, 0],
    );
    let watchdog = Watchdog::arm()?;
    let trap = unsafe { vectors::run_el0(&mut frame, space.root(), kernel.root())? };
    if trap == TrapKind::Irq {
        watchdog.consume_irq(&mut frame)?;
        return None;
    }
    drop(watchdog);
    if trap != TrapKind::Sync || frame.spsr & 0xf != 0 {
        return None;
    }
    match outcome {
        Outcome::Read(_) | Outcome::Write(_) => {
            let site = CallSite::arm_svc(frame.esr, frame.spsr, frame.elr, frame.sp_el0, &frame.x)?;
            let expected = if mode == 0 { 45 } else { 46 };
            (site.call.decode() == Some(Syscall::Exit) && site.call.args()[0] == expected)
                .then_some(())
        }
        Outcome::TranslationFault
        | Outcome::WriteTranslationFault
        | Outcome::WritePermissionFault => {
            let ec = (frame.esr >> 26) & 0x3f;
            let fsc = frame.esr & 0x3f;
            let expected_fsc = if matches!(outcome, Outcome::WritePermissionFault) {
                (0xd..=0xf).contains(&fsc)
            } else {
                (4..=7).contains(&fsc)
            };
            let write = frame.esr & (1 << 6) != 0;
            (ec == 0x24
                && expected_fsc
                && frame.esr & (1 << 10) == 0
                && write == (mode == 1)
                && frame.far == target as u64)
                .then_some(())
        }
    }
}

fn load<'a>(
    pool: &'a PhysicalMemoryManager,
    hhdm: usize,
    plan: &StaticImagePlan<'_>,
) -> Option<UserAddressSpace<'a>> {
    unsafe { UserAddressSpace::load_static(pool, hhdm, plan) }
}

pub(super) fn run(
    data: &[u8],
    pool: &PhysicalMemoryManager,
    kernel: &Mmu<'_>,
    hhdm: usize,
    uart: &mut impl Write,
) -> Option<()> {
    const DATA: usize = USER_START + 0x800000;
    const SHARED: usize = DATA + 2 * PAGE_SIZE;
    let plan = ElfDecoder::parse(data, Architecture::Aarch64)
        .ok()?
        .bounded_static_plan(
            USER_START..USER_END,
            STACK_START..STACK_TOP,
            MAX_IMAGE_BYTES,
        )
        .ok()?;
    let entry = plan.entry();
    let baseline = pool.available_memory();
    let mut a = load(pool, hhdm, &plan)?;
    let mut b = load(pool, hhdm, &plan)?;
    a.map_region(DATA..DATA + PAGE_SIZE, UserAccess::NoAccess, DATA, &[])?;
    let phys = a.page(DATA)?.0;
    // Actual EL0 load/store of invalid nonpresent descriptor and an absent
    // stack guard. FAR, FSC, EC, WnR and restored root are checked.
    access(&a, kernel, entry, DATA, Outcome::TranslationFault)?;
    access(&a, kernel, entry, DATA, Outcome::WriteTranslationFault)?;
    access(&a, kernel, entry, GUARD_START, Outcome::TranslationFault)?;
    a.protect_region(DATA..DATA + PAGE_SIZE, UserAccess::ReadWrite)?;
    access(&a, kernel, entry, DATA, Outcome::Write(0x5a))?;
    a.protect_region(DATA..DATA + PAGE_SIZE, UserAccess::NoAccess)?;
    access(&a, kernel, entry, DATA, Outcome::TranslationFault)?;
    if a.page(DATA)? != (phys, UserAccess::NoAccess)
        || a.map_region(DATA..DATA + PAGE_SIZE, UserAccess::ReadWrite, DATA, &[])
            .is_some()
    {
        return None;
    }
    a.protect_region(DATA..DATA + PAGE_SIZE, UserAccess::ReadOnly)?;
    access(&a, kernel, entry, DATA, Outcome::Read(0x5a))?;
    access(&a, kernel, entry, DATA, Outcome::WritePermissionFault)?;
    a.protect_region(DATA..DATA + PAGE_SIZE, UserAccess::NoAccess)?;
    a.unmap_region(DATA..DATA + PAGE_SIZE)?;
    access(&a, kernel, entry, DATA, Outcome::TranslationFault)?;
    writeln!(uart,"[Green Tea] ARM EL0 nonpresent and guard: actual read/write translation faults, RO permission fault, restore PA/data and unmap OK").ok()?;

    let preborrow = pool.available_memory();
    let owner = a.new_shared_page()?;
    let weak = Arc::downgrade(&owner);
    let frame = owner.frames()[0].as_usize();
    a.map_borrowed_page(SHARED, &owner, 0, UserAccess::ReadWrite)?;
    b.map_borrowed_page(SHARED, &owner, 0, UserAccess::ReadOnly)?;
    if a.page(SHARED)?.0 != frame
        || b.page(SHARED)?.0 != frame
        || Arc::strong_count(&owner) != 3
        || b.protect_region(SHARED..SHARED + PAGE_SIZE, UserAccess::ReadWrite)
            .is_some()
        || a.protect_region(SHARED..SHARED + PAGE_SIZE, UserAccess::ReadExecute)
            .is_some()
    {
        return None;
    }
    access(&a, kernel, entry, SHARED, Outcome::Write(0xa2))?;
    access(&b, kernel, entry, SHARED, Outcome::Read(0xa2))?;
    access(&b, kernel, entry, SHARED, Outcome::WritePermissionFault)?;
    drop(owner);
    if weak.strong_count() != 2 {
        return None;
    }
    b.protect_region(SHARED..SHARED + PAGE_SIZE, UserAccess::NoAccess)?;
    access(&b, kernel, entry, SHARED, Outcome::TranslationFault)?;
    if weak.strong_count() != 2 {
        return None;
    }
    b.protect_region(SHARED..SHARED + PAGE_SIZE, UserAccess::ReadOnly)?;
    access(&b, kernel, entry, SHARED, Outcome::Read(0xa2))?;
    a.protect_region(SHARED..SHARED + PAGE_SIZE, UserAccess::NoAccess)?;
    a.unmap_region(SHARED..SHARED + PAGE_SIZE)?;
    if weak.strong_count() != 1 {
        return None;
    }
    access(&a, kernel, entry, SHARED, Outcome::TranslationFault)?;
    access(&b, kernel, entry, SHARED, Outcome::Read(0xa2))?;
    b.unmap_region(SHARED..SHARED + PAGE_SIZE)?;
    if weak.upgrade().is_some() || pool.available_memory() != preborrow {
        return None;
    }
    drop(weak);

    // Independent final-borrower root destruction, without explicit unmap.
    let before_destroy = pool.available_memory();
    let owner = b.new_shared_page()?;
    let weak = Arc::downgrade(&owner);
    b.map_borrowed_page(SHARED, &owner, 0, UserAccess::ReadOnly)?;
    drop(owner);
    access(&b, kernel, entry, SHARED, Outcome::Read(0))?;
    // The full address space owns more than just the borrowed page; after
    // its teardown the common pool must have regained all its owned frames.
    drop(b);
    if weak.upgrade().is_some() || pool.available_memory() <= before_destroy {
        return None;
    }
    drop(weak);
    drop(a);
    if pool.available_memory() != baseline {
        return None;
    }
    writeln!(uart,"[Green Tea] ARM EL0 borrowed pin: cross-root guest write/read, RO fault, nonpresent pin retained, creator drop, last unmap/destroy reclaim OK").ok()
}
