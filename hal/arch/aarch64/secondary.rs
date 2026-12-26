//! Opt-in PSCI secondary qualification. No secondary runs the shared heap,
//! page-table manager, scheduler, BSP vector handler or kernel logging.
//! A physical, position-independent entry runs one local GIC timer proof
//! with caches/MMU off, stops local delivery and powers itself OFF. Until
//! firmware confirms OFF the BSP must retain the private stack/context.
use super::{
    early_irq::SecondaryGic,
    mmu::{translate, translated, Mmu, Probe},
    smp_dt::{Conduit, PowerTransition, Topology, MAX_CPUS},
};
use crate::{
    arch::{
        local_irq,
        timer::{counter, frequency},
    },
    boot_frames::PAGE_SIZE,
    pmm_pool::PhysicalMemoryManager,
};
use core::{arch::asm, fmt::Write, mem::offset_of, ptr};
use limine::memory_map::{Entry, EntryType};
#[path = "secondary_entry.rs"]
mod secondary_entry;

const VERSION: u64 = 0x8400_0000;
const CPU_ON: u64 = 0xc400_0003;
const CPU_OFF: u64 = 0x8400_0002;
const AFFINITY_INFO: u64 = 0xc400_0004;
const FEATURES: u64 = 0x8400_000a;
const OFF: i32 = 1;
const MAGIC: u64 = 0x4754_4150;
const PAGES: usize = 2;
const RD_SCRATCH: usize = 0x24000;

/// The physical entry's only writable storage. It uses no global kernel
/// pointer, no HHDM, no shared cache line with the running BSP. The BSP
/// does not inspect this payload until PSCI reports that PE is OFF.
#[repr(C, align(64))]
struct Context {
    magic: u64,
    target: u64,
    stack_top: u64,
    conduit: u64,
    kind: u64,
    dist: u64,
    local: u64,
    timer: u64,
    cookie: u64,
    state: u64,
    observed_affinity: u64,
    observed_sp: u64,
    observed_tpidr: u64,
    observed_el: u64,
    observed_sctlr: u64,
    enabled_before: u64,
    enabled_after: u64,
    token: u64,
    elapsed: u64,
    timer_ctl: u64,
    returned_cookie: u64,
    esr: u64,
    far: u64,
    off_result: u64,
}
const _: () = {
    assert!(core::mem::size_of::<Context>() <= PAGE_SIZE);
    assert!(offset_of!(Context, magic) == 0);
};

fn psci(method: Conduit, func: u64, a: u64, b: u64, c: u64) -> i32 {
    let mut result = func;
    unsafe {
        match method {
            Conduit::Hvc => {
                asm!("hvc #0", inlateout("x0")result,inlateout("x1")a=>_,inlateout("x2")b=>_,inlateout("x3")c=>_,clobber_abi("C"),options(nostack))
            }
            Conduit::Smc => {
                asm!("smc #0", inlateout("x0")result,inlateout("x1")a=>_,inlateout("x2")b=>_,inlateout("x3")c=>_,clobber_abi("C"),options(nostack))
            }
        }
    }
    result as i32
}
fn affinity_info(method: Conduit, target: u64) -> i32 {
    psci(method, AFFINITY_INFO, target, 0, 0)
}
fn cache_line() -> Option<usize> {
    let ctr: u64;
    unsafe {
        asm!("mrs {}, CTR_EL0",out(reg)ctr,options(nomem,nostack));
    }
    let line = 4usize << ((ctr >> 16) & 15);
    (line <= PAGE_SIZE).then_some(line)
}
/// Clean exclusively owned pages to PoC before releasing their physical
/// aliases to the MMU/cache-disabled PE. Do not touch those pages again
/// until it is OFF. Invalidate the BSP's clean aliases on return.
unsafe fn cache_transfer(va: usize, bytes: usize, clean: bool) -> Option<()> {
    let line = cache_line()?;
    if va % line != 0 || bytes % line != 0 || va.checked_add(bytes).is_none() {
        return None;
    }
    for off in (0..bytes).step_by(line) {
        if clean {
            asm!("dc cvac, {}",in(reg)va+off,options(nostack));
        } else {
            asm!("dc ivac, {}",in(reg)va+off,options(nostack));
        }
    }
    asm!("dsb sy", options(nostack));
    Some(())
}
fn mmio_page(phys: usize, entries: &[&Entry], dtb_lo: u64, dtb_hi: u64, uart_phys: usize) -> bool {
    let Some(end) = phys.checked_add(PAGE_SIZE) else {
        return false;
    };
    phys != 0
        && phys % PAGE_SIZE == 0
        && end <= 1usize << 48
        && phys != uart_phys
        && !((phys as u64) < dtb_hi && dtb_lo < (end as u64))
        && !entries.iter().any(|e| {
            e.entry_type != EntryType::RESERVED
                && e.base < (end as u64)
                && e.base.saturating_add(e.length) > (phys as u64)
        })
}
fn read_rd_typer(mmu: &mut Mmu<'_>, phys: usize) -> Option<u64> {
    if translate(RD_SCRATCH, Probe::El1Read).is_some() {
        return None;
    }
    unsafe {
        mmu.map_device_read_only(RD_SCRATCH, phys)?;
    }
    let value = if translate(RD_SCRATCH, Probe::El1Read) == Some(phys)
        && translate(RD_SCRATCH, Probe::El1Write).is_none()
        && translate(RD_SCRATCH, Probe::El0Read).is_none()
    {
        Some(unsafe {
            u64::from(ptr::read_volatile((RD_SCRATCH + 8) as *const u32))
                | (u64::from(ptr::read_volatile((RD_SCRATCH + 12) as *const u32)) << 32)
        })
    } else {
        None
    };
    unsafe {
        mmu.unmap_device_read_only(RD_SCRATCH, phys)?;
    }
    if translate(RD_SCRATCH, Probe::El1Read).is_some() {
        return None;
    }
    value
}
fn gic_local(
    target: u64,
    gic: SecondaryGic,
    entries: &[&Entry],
    dtb_lo: u64,
    dtb_hi: u64,
    uart: usize,
    mmu: &mut Mmu<'_>,
) -> Option<usize> {
    if gic.kind == 2 {
        return mmio_page(gic.local, entries, dtb_lo, dtb_hi, uart).then_some(gic.local);
    }
    if gic.kind != 3 {
        return None;
    }
    // Single DT redistributor region only. Discover affinity from real
    // GICR_TYPER, not a logical CPU index. Standard non-VLPIS stride or
    // firmware-specified stride; never guess VLPIS geometry.
    let affinity = ((target >> 8) & 0xff00_0000) | (target & 0x00ff_ffff);
    let region_end = gic.local.checked_add(gic.local_size)?;
    let mut found = None;
    for i in 0..MAX_CPUS {
        let rd = gic
            .local
            .checked_add(i.checked_mul(gic.redistributor_stride)?)?;
        let sgi = rd.checked_add(0x10000)?;
        if rd.checked_add(0x20000)? > region_end
            || !mmio_page(rd, entries, dtb_lo, dtb_hi, uart)
            || !mmio_page(sgi, entries, dtb_lo, dtb_hi, uart)
        {
            return None;
        }
        let typer = read_rd_typer(mmu, rd)?;
        if typer == u64::MAX || typer & (1 << 1) != 0 {
            return None;
        }
        if typer >> 32 == affinity && found.replace(rd).is_some() {
            return None;
        }
        if typer & (1 << 4) != 0 {
            return found;
        }
    }
    // Bounded scan must actually observe Last, not silently choose a
    // prefix of an unvalidated or larger redistributor region.
    None
}
fn code_phys(entries: &[&Entry]) -> Option<usize> {
    let (start, end) = secondary_entry::extent();
    let len = end.checked_sub(start)?;
    if len == 0 || len > 2 * PAGE_SIZE || start % PAGE_SIZE != 0 {
        return None;
    }
    let phys = translate(start, Probe::El1Read)?;
    if phys % PAGE_SIZE != 0
        || !translated(start, phys, len, Probe::El1Read)
        || (start..end).step_by(PAGE_SIZE).any(|va| {
            translate(va, Probe::El0Read).is_some() || translate(va, Probe::El1Write).is_some()
        })
    {
        return None;
    }
    let last = phys.checked_add(len)?;
    if !entries.iter().any(|e| {
        e.entry_type == EntryType::EXECUTABLE_AND_MODULES
            && e.base <= phys as u64
            && e.base
                .checked_add(e.length)
                .is_some_and(|end| end >= last as u64)
    }) {
        return None;
    }
    Some(phys)
}
fn wait_for_off(method: Conduit, target: u64) -> Result<(), (bool, i32)> {
    let start = counter();
    let Some(budget) = frequency().checked_mul(5) else {
        return Err((false, -1));
    };
    if budget == 0 {
        return Err((false, -1));
    }
    let mut transition = PowerTransition::default();
    let mut last = -1;
    for _ in 0..5_000_000 {
        last = affinity_info(method, target);
        match transition.observe(last) {
            Ok(true) => return Ok(()),
            Ok(false) => {}
            Err(()) => return Err((transition.observed_up, last)),
        }
        if counter().wrapping_sub(start) >= budget {
            return Err((transition.observed_up, last));
        }
        local_irq::relax();
    }
    Err((transition.observed_up, last))
}

fn qualify_one(
    method: Conduit,
    target: u64,
    entry: usize,
    gic: SecondaryGic,
    local: usize,
    pool: &PhysicalMemoryManager,
    hhdm: usize,
    uart: &mut impl Write,
) -> Option<()> {
    if affinity_info(method, target) != OFF {
        writeln!(
            uart,
            "[ARM-SECONDARY-FAIL] target affinity={:#x} not confirmed OFF",
            target
        )
        .ok()?;
        return None;
    }
    let baseline = pool.available_memory();
    let arena = pool.alloc_contiguous_below(PAGES, 1usize << 48)?;
    let phys = arena.as_usize();
    let Some(va) = hhdm
        .checked_add(phys)
        .filter(|v| translated(*v, phys, PAGES * PAGE_SIZE, Probe::El1Write))
    else {
        pool.free_contiguous(arena, PAGES);
        return None;
    };
    let context = va as *mut Context;
    let stack_top = phys.checked_add(PAGES * PAGE_SIZE)?;
    let cookie = 0x4455_4e49_5441_5000u64 ^ target;
    unsafe {
        ptr::write_bytes(va as *mut u8, 0, PAGES * PAGE_SIZE);
        ptr::write(
            context,
            Context {
                magic: MAGIC,
                target,
                stack_top: stack_top as u64,
                conduit: if method == Conduit::Hvc { 1 } else { 2 },
                kind: gic.kind as u64,
                dist: gic.dist as u64,
                local: local as u64,
                timer: gic.timer_intid as u64,
                cookie,
                state: 0,
                observed_affinity: 0,
                observed_sp: 0,
                observed_tpidr: 0,
                observed_el: 0,
                observed_sctlr: 0,
                enabled_before: 0,
                enabled_after: 0,
                token: u64::MAX,
                elapsed: 0,
                timer_ctl: 0,
                returned_cookie: 0,
                esr: 0,
                far: 0,
                off_result: 0,
            },
        );
        if cache_transfer(va, PAGES * PAGE_SIZE, true).is_none() {
            pool.free_contiguous(arena, PAGES);
            return None;
        }
    }
    // PSCI owns the PE power transition. No BSP reads/writes of its shared
    // physical payload and no reuse until firmware confirms actual OFF.
    let result = psci(method, CPU_ON, target, entry as u64, phys as u64);
    if let Err((seen_up, last)) = wait_for_off(method, target) {
        // Intentionally retained until shutdown: a late/pending PE may
        // still reference the physical context/stack. This is not a leak
        // hidden by a fake success. The bounded proof fails closed.
        writeln!(uart,"[ARM-SECONDARY-FAIL] affinity={:#x} CPU_ON={} observed_up={} last_state={} not confirmed OFF; physical pages retained at {:#x}",target,result,seen_up,last,phys).ok()?;
        return None;
    }
    let snapshot = unsafe {
        if cache_transfer(va, PAGES * PAGE_SIZE, false).is_none() {
            return None;
        }
        ptr::read_volatile(context)
    };
    pool.free_contiguous(arena, PAGES);
    let token_id = snapshot.token & if gic.kind == 2 { 0x3ff } else { 0x00ff_ffff };
    let bit = 1u64 << gic.timer_intid;
    if result != 0
        || snapshot.state != 2
        || snapshot.magic != MAGIC
        || snapshot.target != target
        || snapshot.observed_affinity != target
        || snapshot.observed_sp != stack_top as u64
        || snapshot.observed_tpidr != phys as u64
        || snapshot.observed_el != 4
        || snapshot.observed_sctlr & ((1 << 0) | (1 << 2) | (1 << 12) | (1 << 25)) != 0
        || snapshot.enabled_before & bit == 0
        || snapshot.enabled_after & bit != 0
        || token_id != gic.timer_intid as u64
        || snapshot.elapsed == 0
        || snapshot.elapsed >= frequency()
        || snapshot.timer_ctl & 5 != 5
        || snapshot.returned_cookie != cookie
        || pool.available_memory() != baseline
    {
        writeln!(uart,"[ARM-SECONDARY-FAIL] affinity={:#x} CPU_ON={} state={:#x} el={:#x} sctlr={:#x} seen={:#x} sp={:#x} tpidr={:#x} enable={:#x}/{:#x} token={:#x} ticks={} ctl={:#x} esr={:#x} far={:#x} off={:#x}",target,result,snapshot.state,snapshot.observed_el,snapshot.observed_sctlr,snapshot.observed_affinity,snapshot.observed_sp,snapshot.observed_tpidr,snapshot.enabled_before,snapshot.enabled_after,snapshot.token,snapshot.elapsed,snapshot.timer_ctl,snapshot.esr,snapshot.far,snapshot.off_result).ok()?;
        return None;
    }
    writeln!(uart,"[Green Tea] ARM PSCI secondary affinity={:#x} EL1 physical stack/TPIDR verified; GICv{} timer ACK/EOI intid={} ticks={}; CPU_OFF confirmed, frames reclaimed",target,gic.kind,token_id,snapshot.elapsed).ok()
}

#[allow(clippy::too_many_arguments)]
pub(super) fn prove(
    topology: Topology,
    gic: SecondaryGic,
    entries: &[&Entry],
    dtb_lo: u64,
    dtb_hi: u64,
    uart_phys: usize,
    mmu: &mut Mmu<'_>,
    pool: &PhysicalMemoryManager,
    hhdm: usize,
    uart: &mut impl Write,
) -> Option<()> {
    if local_irq::enabled() {
        return None;
    }
    if topology.count() == 1 {
        return writeln!(
            uart,
            "[Green Tea] ARM PSCI secondary: no secondary in firmware topology; BSP-only"
        )
        .ok();
    }
    let method = topology.conduit?;
    let version = psci(method, VERSION, 0, 0, 0);
    if version < 0 || (version as u32) < 2 {
        return None;
    }
    if (version as u32) >> 16 >= 1 {
        for f in [CPU_ON, CPU_OFF, AFFINITY_INFO] {
            if psci(method, FEATURES, f, 0, 0) < 0 {
                return None;
            }
        }
    }
    if affinity_info(method, topology.boot) != 0
        || !mmio_page(gic.dist, entries, dtb_lo, dtb_hi, uart_phys)
        || !(16..32).contains(&gic.timer_intid)
    {
        return None;
    }
    let entry = code_phys(entries)?;
    let before = pool.available_memory();
    let mut count = 0;
    for target in topology.secondaries() {
        let local = gic_local(target, gic, entries, dtb_lo, dtb_hi, uart_phys, mmu)?;
        qualify_one(method, target, entry, gic, local, pool, hhdm, uart)?;
        count += 1;
    }
    if count != topology.count() - 1 || pool.available_memory() != before {
        return None;
    }
    writeln!(uart,"[Green Tea] ARM PSCI secondary proof: powered on/off={} firmware={:#x} conduit={:?}; local timer ACK/EOI and exact PMM reclaim; BSP-only runtime",count,version,method).ok()
}
