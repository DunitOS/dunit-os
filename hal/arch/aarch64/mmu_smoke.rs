//! Native hardware smoke: CPU translations, permission faults through AT,
//! volatile mapped-memory access, and common PMM accounting after teardown.
use super::mmu::{translate, Access, Mmu, Probe};
use crate::{
    boot_frames::PAGE_SIZE,
    pmm_pool::{PhysicalAddress, PhysicalMemoryManager},
};
use core::{fmt::Write, ptr};

pub(super) fn run(
    mmu: &mut Mmu<'_>,
    pool: &PhysicalMemoryManager,
    hhdm: usize,
    entries: usize,
    bounds: (usize, usize),
    uart: &mut impl Write,
) -> Option<()> {
    // Separate from the UART and future interrupt-controller devices.
    const A: usize = 0x4000_0000;
    const B: usize = A + PAGE_SIZE;
    const C: usize = 0x1_0000_0000;
    const D: usize = 0x80_0000_0000;
    let baseline = pool.available_memory();
    let pa = mmu.map_ram(A, Access::ReadWrite)?;
    let pb = mmu.map_ram(B, Access::ReadWrite)?;
    if pa == pb
        || translate(A, Probe::El1Write) != Some(pa)
        || translate(A, Probe::El0Read).is_some()
        || translate(B, Probe::El1Read) != Some(pb)
    {
        return None;
    }
    let expected = 0x44554e4954000000_u64 ^ pa as u64;
    let alias = A as *mut u64;
    if unsafe { ptr::read_volatile(alias) } != 0 {
        return None;
    }
    unsafe { ptr::write_volatile(alias, expected) };
    let direct = hhdm.checked_add(pa)? as *mut u64;
    let observed = unsafe { ptr::read_volatile(direct) };
    if observed != expected {
        return None;
    }
    writeln!(
        uart,
        "[Green Tea] shared PMM: map={} span={:#x}..{:#x} frame={:#x} readback={:#x}",
        entries, bounds.0, bounds.1, pa, observed
    )
    .ok()?;
    let map_free = pool.available_memory();
    // Reject invalid VA, duplicates and device unmap before releasing anything.
    for bad in [0, A + 1, 0xffff_8000_0000_0000, A] {
        if mmu.map_ram(bad, Access::ReadWrite).is_some() {
            return None;
        }
    }
    if unsafe { mmu.unmap_ram(super::early_uart::VA) }.is_some()
        || pool.available_memory() != map_free
    {
        return None;
    }

    let pc = mmu.map_ram(C, Access::ReadOnly)?;
    let pd = mmu.map_ram(D, Access::ReadWrite)?;
    let ro = C as *const u64;
    unsafe { ptr::write_volatile(hhdm.checked_add(pc)? as *mut u64, expected ^ 1) };
    if unsafe { ptr::read_volatile(ro) } != expected ^ 1
        || translate(C, Probe::El1Read) != Some(pc)
        || translate(C, Probe::El1Write).is_some()
        || translate(C, Probe::El0Read).is_some()
        || translate(D, Probe::El1Write) != Some(pd)
    {
        return None;
    }
    unsafe { ptr::write_volatile(D as *mut u64, expected ^ 2) };
    if unsafe { ptr::read_volatile(hhdm.checked_add(pd)? as *const u64) } != expected ^ 2 {
        return None;
    }
    // Keep B mapped so A's table path is retained. The next allocation
    // holds A's old frame, forcing a valid remap to a different physical page.
    unsafe { mmu.unmap_ram(A)? };
    if translate(A, Probe::El1Read).is_some() || translate(B, Probe::El1Read) != Some(pb) {
        return None;
    }
    let hold = pool.alloc_frame()?;
    if hold.0 != pa {
        return None;
    }
    let new_pa = mmu.map_ram(A, Access::ReadWrite)?;
    if new_pa == pa
        || translate(A, Probe::El1Write) != Some(new_pa)
        || unsafe { ptr::read_volatile(alias) } != 0
    {
        return None;
    }
    unsafe { ptr::write_volatile(alias, expected ^ 3) };
    if unsafe { ptr::read_volatile(hhdm.checked_add(new_pa)? as *const u64) } != expected ^ 3
        || unsafe { ptr::read_volatile(direct) } != expected
    {
        return None;
    }
    pool.free_frame(hold);
    for va in [A, B, C, D] {
        unsafe { mmu.unmap_ram(va)? };
        if translate(va, Probe::El1Read).is_some() {
            return None;
        }
        if unsafe { mmu.unmap_ram(va) }.is_some() {
            return None;
        }
    }
    if pool.available_memory() != baseline {
        return None;
    }

    // Exercise the common contiguous allocator and stats under the same boot
    // ownership; all normal mappings and intermediate tables are now gone.
    let block = pool.alloc_contiguous(3)?;
    for page in 0..3 {
        let phys = block.0.checked_add(page * PAGE_SIZE)?;
        if !bounds.0.le(&phys)
            || phys >= bounds.1
            || !super::mmu::translated(hhdm.checked_add(phys)?, phys, PAGE_SIZE, Probe::El1Write)
        {
            return None;
        }
    }
    pool.free_contiguous(PhysicalAddress(block.0), 3);
    let (total, free) = pool.stats_bytes();
    if free != baseline as u64 || total < free {
        return None;
    }
    writeln!(uart,
        "[Green Tea] AArch64 MMU: root={:#x} old-frame={:#x} new-frame={:#x} RO/EL0 denied; unmap TLB and reclamation OK; free={}",
        mmu.root(), pa, new_pa, free
    ).ok()
}
