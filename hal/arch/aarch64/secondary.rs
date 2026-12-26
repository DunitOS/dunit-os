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
#[cfg(feature = "arm-secondary-atomic-probe")]
#[path = "secondary_atomic.rs"]
mod secondary_atomic;
#[cfg(feature = "arm-secondary-child-pmm-probe")]
#[path = "secondary_child_pmm.rs"]
mod secondary_child_pmm;
#[cfg(feature = "arm-secondary-mailbox-probe")]
#[path = "secondary_compute.rs"]
mod secondary_compute;
#[path = "secondary_entry.rs"]
mod secondary_entry;
#[cfg(feature = "arm-secondary-el0-probe")]
#[path = "secondary_el0.rs"]
mod secondary_el0;
#[cfg(feature = "arm-secondary-el0-timer-probe")]
#[path = "secondary_el0_timer.rs"]
mod secondary_el0_timer;
#[cfg(feature = "arm-secondary-el0-alt-probe")]
#[path = "secondary_el0_alt.rs"]
mod secondary_el0_alt;
#[cfg(feature = "arm-secondary-fanout-probe")]
#[path = "secondary_fanout.rs"]
mod secondary_fanout;
#[cfg(feature = "arm-secondary-mmu-probe")]
#[path = "secondary_mmu.rs"]
mod secondary_mmu;
use core::sync::atomic::AtomicU64;
#[cfg(feature = "arm-secondary-mmu-probe")]
use core::sync::atomic::Ordering;

const VERSION: u64 = 0x8400_0000;
const CPU_ON: u64 = 0xc400_0003;
const CPU_OFF: u64 = 0x8400_0002;
const AFFINITY_INFO: u64 = 0xc400_0004;
const FEATURES: u64 = 0x8400_000a;
const OFF: i32 = 1;
const MAGIC: u64 = 0x4754_4150;
const PAGES: usize = if cfg!(feature = "arm-secondary-mmu-probe") {
    3
} else {
    2
};
const RD_SCRATCH: usize = 0x24000;
#[cfg(feature = "arm-secondary-mmu-probe")]
const HANDSHAKE_BSP_VA: usize = 0x25000;

/// AP-private timer IRQ qualification only. No ordinary process state,
/// task migration or AP scheduler object is exposed here.
#[repr(C)]
#[derive(Default)]
struct El0TimerTrial {
    selected: u64,
    restored: u64,
    deadline: u64,
    arrival: u64,
    token: u64,
    ctl: u64,
    spsr: u64,
    elr: u64,
    sp: u64,
    irq_count: u64,
    regs: u64,
    result: u64,
}
#[repr(C)]
#[derive(Default)]
struct El0TimerContext {
    stub: u64,
    stub_phys: u64,
    gic_high: u64,
    entry: u64,
    svc_after: u64,
    timeout_entry: u64,
    mode: u64,
    saved_sp: u64,
    saved_vbar: u64,
    normal: El0TimerTrial,
    timeout: El0TimerTrial,
    svc_esr: u64,
    svc_elr: u64,
    svc_sp: u64,
    svc_regs: u64,
    failure_esr: u64,
    failure_far: u64,
    // BSP-only physical flag readback after authoritative OFF.
    stack_flag: u64,
}

/// Fixed AP-private saved architectural frame and owner witnesses. Not
/// a production task structure. Two roots and frames retained until OFF.
#[repr(C)]
#[derive(Default)]
struct El0AltTask {
    root:u64,code_phys:u64,stack_phys:u64,stack_alias:u64,canary:u64,
    selections:u64,restores:u64,ready:u64,saved:u64,resumed:u64,done:u64,
    ready_esr:u64,ready_elr:u64,irq_deadline:u64,irq_arrival:u64,irq_token:u64,irq_ctl:u64,
    irq_regs:u64,irq_spsr:u64,irq_elr:u64,irq_sp:u64,done_esr:u64,done_elr:u64,done_regs:u64,done_sp:u64,
    regs:[u64;31],frame_sp:u64,frame_elr:u64,frame_spsr:u64,
    // BSP-only physical contents read after OFF.
    stack_flag:u64,stack_sentinel:u64,stack_cookie:u64,stack_brk:u64,
}
#[repr(C)]
#[derive(Default)]
struct El0AltContext {
    stub:u64,stub_phys:u64,entry:u64,loop_entry:u64,after_done:u64,
    saved_sp:u64,saved_vbar:u64,current:u64,stage:u64,switches:u64,kernel_switches:u64,
    result:u64,restored:u64,failure_esr:u64,failure_far:u64,
    a:El0AltTask,b:El0AltTask,
}

/// The physical entry's only writable storage. It uses no global kernel
/// pointer, no HHDM, no shared cache line with the running BSP. The BSP
/// does not inspect this payload until PSCI reports that PE is OFF.
#[repr(C, align(64))]
#[derive(Default)]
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
    // Zero root selects the already verified physical-only path.
    ap_low: u64,
    ap_high: u64,
    ap_tcr: u64,
    ap_mair: u64,
    code_phys: u64,
    code_high: u64,
    arena_phys: u64,
    ctx_high: u64,
    stack_high_top: u64,
    guard_high: u64,
    handshake_high: u64,
    ipi_sender: u64,
    observed_low: u64,
    observed_high: u64,
    observed_tcr: u64,
    observed_mair: u64,
    observed_ap_sctlr: u64,
    observed_high_pc: u64,
    observed_high_sp: u64,
    observed_high_tpidr: u64,
    ap_checks: u64,
    ipi_token: u64,
    ipi_elapsed: u64,
    ipi_wait_ticks: u64,
    after_ap_sctlr: u64,
    mailbox_rounds: u64,
    mailbox_completed: u64,
    mailbox_irqs: u64,
    mailbox_digest: u64,
    probe_va: u64,
    probe_old_pa: u64,
    probe_new_pa: u64,
    probe_old_desc: u64,
    probe_new_desc: u64,
    probe_slot: u64,
    probe_old_value: u64,
    probe_new_value: u64,
    probe_checks: u64,
    probe_fault_stage: u64,
    probe_fault_esr: u64,
    probe_fault_far: u64,
    // BSP-only returned descriptor observation after authoritative OFF.
    probe_retire_state: u64,
    async_irq_mode: u64,
    async_irq_phase: u64,
    async_irq_status: u64,
    async_irq_token: u64,
    async_irq_count: u64,
    async_irq_regs_verified: u64,
    async_irq_spsr: u64,
    async_irq_sp: u64,
    async_irq_tpidr: u64,
    rust_compute_entry: u64,
    rust_compute_phys: u64,
    rust_entry_checks: u64,
    rust_calls: u64,
    rust_rejects: u64,
    rust_observed_pc: u64,
    atomic_entry: u64,
    atomic_shared_va: u64,
    atomic_shared_phys: u64,
    atomic_index: u64,
    atomic_count: u64,
    atomic_checks: u64,
    atomic_attempted: u64,
    atomic_done: u64,
    atomic_ticket: u64,
    atomic_stale: u64,
    atomic_retries: u64,
    atomic_pc: u64,
    child_pmm_entry: u64,
    child_control_va: u64,
    child_control_phys: u64,
    child_data_va: u64,
    child_data_phys: u64,
    child_checks: u64,
    child_attempted: u64,
    child_done: u64,
    child_frame: u64,
    child_value: u64,
    child_oom: u64,
    child_pc: u64,
    // Zero disables the independent, private EL0 qualification.
    el0_stub: u64,
    el0_stub_phys: u64,
    el0_root: u64,
    el0_code_phys: u64,
    el0_stack_phys: u64,
    el0_entry: u64,
    el0_stack_top: u64,
    el0_stack_alias: u64,
    el0_guard: u64,
    el0_after_svc: u64,
    el0_guard_load: u64,
    el0_code_write: u64,
    el0_saved_sp: u64,
    el0_saved_vbar: u64,
    el0_phase: u64,
    el0_result: u64,
    el0_selected_root: u64,
    el0_restored_root: u64,
    el0_svc_esr: u64,
    el0_svc_elr: u64,
    el0_guard_esr: u64,
    el0_guard_far: u64,
    el0_write_esr: u64,
    el0_write_far: u64,
    el0_nx_esr: u64,
    el0_nx_far: u64,
    el0_failure_esr: u64,
    el0_failure_far: u64,
    // BSP-only physical stack readback, after authoritative OFF.
    el0_stack_value: u64,
    el0_stack_brk: u64,
    // Separate actual second EL0 attempt with an unexpected SVC immediate.
    // Never overwrites the accepted-path or restoration witnesses.
    el0_mode: u64,
    el0_reject_entry: u64,
    el0_reject_phase: u64,
    el0_reject_esr: u64,
    el0_reject_elr: u64,
    el0_reject_selected: u64,
    el0_reject_restored: u64,
    el0_timer: El0TimerContext,
    el0_alt: El0AltContext,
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
#[cfg(feature = "arm-secondary-mmu-probe")]
unsafe fn discard_initial_handshake_alias(va: usize) -> Option<()> {
    let line = cache_line()?;
    if va % PAGE_SIZE != 0 {
        return None;
    }
    for off in (0..PAGE_SIZE).step_by(line) {
        asm!("dc civac, {}",in(reg)va+off,options(nostack));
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
#[cfg(not(feature = "arm-secondary-mmu-probe"))]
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

/// Coherent, identically attributed AP/BSP aliases. Separate publication
/// and reply cache lines: only BSP writes command, only AP writes reply.
/// Padding is for locality, not a correctness assumption about CTR_EL0.
#[repr(C, align(64))]
struct Handshake {
    target_mask: AtomicU64,
    ready: AtomicU64,
    _pad_ready: [u8; 48],
    command: AtomicU64,
    generation: AtomicU64,
    _pad_command: [u8; 48],
    reply: AtomicU64,
    ack: AtomicU64,
}
const _: () = assert!(core::mem::size_of::<Handshake>() <= PAGE_SIZE);
#[cfg(feature = "arm-secondary-mmu-probe")]
impl Handshake {
    fn new() -> Self {
        Self {
            target_mask: AtomicU64::new(0),
            ready: AtomicU64::new(0),
            _pad_ready: [0; 48],
            command: AtomicU64::new(0),
            generation: AtomicU64::new(0),
            _pad_command: [0; 48],
            reply: AtomicU64::new(0),
            ack: AtomicU64::new(0),
        }
    }
}
#[cfg(feature = "arm-secondary-mmu-probe")]
fn bsp_sender(gic: SecondaryGic) -> Option<u64> {
    if translate(gic.dist_va, Probe::El1Write) != Some(gic.dist)
        || translate(gic.dist_va, Probe::El0Read).is_some()
    {
        return None;
    }
    if gic.kind == 2 {
        let mask = unsafe { ptr::read_volatile((gic.dist_va + 0x800) as *const u8) };
        if !mask.is_power_of_two() {
            return None;
        }
        Some(mask.trailing_zeros() as u64)
    } else if gic.kind == 3 {
        Some(u64::MAX)
    } else {
        None
    }
}
#[cfg(feature = "arm-secondary-mmu-probe")]
fn send_ipi(gic: SecondaryGic, target: u64, mask: u64, sender: u64) -> Option<()> {
    if local_irq::enabled() {
        return None;
    }
    if gic.kind == 2 {
        // GICD_ITARGETSR0 is banked; the target AP reported its actual
        // CPU interface's one-hot mask, not a guessed MPIDR index.
        if mask > 0xff
            || !mask.is_power_of_two()
            || sender >= 8
            || mask == (1 << sender)
            || translate(gic.dist_va, Probe::El1Write) != Some(gic.dist)
        {
            return None;
        }
        unsafe {
            asm!("dsb sy", options(nostack));
            ptr::write_volatile((gic.dist_va + 0xf00) as *mut u32, ((mask as u32) << 16) | 1);
            asm!("dsb sy", "isb", options(nostack));
        }
    } else if gic.kind == 3 {
        let aff0 = target & 0xff;
        if aff0 >= 16 || mask != 0 {
            return None;
        }
        // Directed SGI1 Group1: Aff3/Aff2/Aff1 from actual MPIDR, no IRM
        // broadcast or range-selector guessing.
        let value = (((target >> 32) & 0xff) << 48)
            | (((target >> 16) & 0xff) << 32)
            | (1 << 24)
            | (((target >> 8) & 0xff) << 16)
            | (1 << aff0);
        unsafe {
            asm!("dsb ishst","msr ICC_SGI1R_EL1, {}","isb",in(reg)value,options(nostack));
        }
    } else {
        return None;
    }
    Some(())
}
#[cfg(all(
    feature = "arm-secondary-mmu-probe",
    not(feature = "arm-secondary-fanout-probe")
))]
fn wait_for_ipi_and_off(
    method: Conduit,
    target: u64,
    gic: SecondaryGic,
    sender: u64,
    va: usize,
    cookie: u64,
) -> Result<bool, (bool, i32)> {
    let start = counter();
    let Some(budget) = frequency().checked_mul(5) else {
        return Err((false, -1));
    };
    let mut transition = PowerTransition::default();
    let mut last = -1;
    let mut sent = false;
    let mut rejected = false;
    let handshake = unsafe { &*(va as *const Handshake) };
    for _ in 0..5_000_000 {
        last = affinity_info(method, target);
        match transition.observe(last) {
            Ok(true) => return Ok(sent),
            Ok(false) => {}
            Err(()) => return Err((transition.observed_up, last)),
        }
        if transition.observed_up && !sent && !rejected {
            // The dedicated BSP and AP aliases have exactly matching
            // normal WBWA/inner-shareable attributes, and the AP is the
            // only writer after release. STLR + Acquire is a real coherent
            // handshake; never invalidate a potentially dirty live line.
            let ready = handshake.ready.load(Ordering::Acquire);
            if ready == cookie {
                let mask = handshake.target_mask.load(Ordering::Acquire);
                if send_ipi(gic, target, mask, sender).is_some() {
                    sent = true;
                } else {
                    rejected = true;
                }
            } else if ready != 0 {
                rejected = true;
            }
        }
        if counter().wrapping_sub(start) >= budget {
            return Err((transition.observed_up, last));
        }
        local_irq::relax();
    }
    Err((transition.observed_up, last))
}

fn make_context(
    method: Conduit,
    target: u64,
    gic: SecondaryGic,
    local: usize,
    stack_top: usize,
    cookie: u64,
) -> Context {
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
        token: u64::MAX,
        ipi_token: u64::MAX,
        ipi_wait_ticks: frequency(),
        ..Context::default()
    }
}

#[cfg(not(feature = "arm-secondary-fanout-probe"))]
fn qualify_one(
    method: Conduit,
    target: u64,
    entry: usize,
    gic: SecondaryGic,
    local: usize,
    pool: &PhysicalMemoryManager,
    hhdm: usize,
    _kernel_mmu: &mut Mmu<'_>,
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
    let stack_top = phys.checked_add(2 * PAGE_SIZE)?;
    #[cfg(feature = "arm-secondary-mmu-probe")]
    let sender = match bsp_sender(gic) {
        Some(sender) => sender,
        None => {
            pool.free_contiguous(arena, PAGES);
            return None;
        }
    };
    #[cfg(feature = "arm-secondary-mmu-probe")]
    let mut roots = match secondary_mmu::ApRoots::prepare(
        pool,
        hhdm,
        entry,
        secondary_entry::extent().1 - secondary_entry::extent().0,
        phys,
        gic,
        local,
        None,
        None,
    ) {
        Some(roots) => roots,
        None => {
            pool.free_contiguous(arena, PAGES);
            return None;
        }
    };
    let cookie = 0x4455_4e49_5441_5000u64 ^ target;
    unsafe {
        ptr::write_bytes(va as *mut u8, 0, PAGES * PAGE_SIZE);
        ptr::write(
            context,
            make_context(method, target, gic, local, stack_top, cookie),
        );
        #[cfg(feature = "arm-secondary-mmu-probe")]
        {
            roots.populate(&mut *context, entry, phys, sender);
        }
        if cache_transfer(va, 2 * PAGE_SIZE, true).is_none() {
            #[cfg(feature = "arm-secondary-mmu-probe")]
            drop(roots);
            pool.free_contiguous(arena, PAGES);
            return None;
        }
        #[cfg(feature = "arm-secondary-mmu-probe")]
        {
            // No HHDM accesses to the handshake page while the AP is live.
            // Drop dirty initial HHDM alias before installing the matching
            // normal-cacheable coherent alias in the active BSP root.
            let hand_phys = phys + 2 * PAGE_SIZE;
            if discard_initial_handshake_alias(va + 2 * PAGE_SIZE).is_none()
                || _kernel_mmu
                    .map_secondary_handshake(HANDSHAKE_BSP_VA, hand_phys)
                    .is_none()
            {
                drop(roots);
                pool.free_contiguous(arena, PAGES);
                return None;
            }
            if translate(HANDSHAKE_BSP_VA, Probe::El1Write) != Some(hand_phys)
                || translate(HANDSHAKE_BSP_VA, Probe::El0Read).is_some()
            {
                _kernel_mmu
                    .unmap_secondary_handshake(HANDSHAKE_BSP_VA, hand_phys)
                    .expect("owned handshake alias");
                drop(roots);
                pool.free_contiguous(arena, PAGES);
                return None;
            }
            ptr::write(HANDSHAKE_BSP_VA as *mut Handshake, Handshake::new());
            asm!("dsb sy", options(nostack));
        }
    }
    // PSCI owns the PE power transition. No BSP reads/writes of its shared
    // physical payload and no reuse until firmware confirms actual OFF.
    #[cfg(feature = "arm-secondary-mmu-probe")]
    roots.submitted();
    let result = psci(method, CPU_ON, target, entry as u64, phys as u64);
    #[cfg(feature = "arm-secondary-mmu-probe")]
    let wait = wait_for_ipi_and_off(method, target, gic, sender, HANDSHAKE_BSP_VA, cookie);
    #[cfg(not(feature = "arm-secondary-mmu-probe"))]
    let wait = wait_for_off(method, target).map(|_| false);
    let ipi_sent = match wait {
        Err((seen_up, last)) => {
            // Intentionally retained until shutdown: a late/pending PE may
            // still reference the physical context/stack. This is not a leak
            // hidden by a fake success. The bounded proof fails closed.
            writeln!(uart,"[ARM-SECONDARY-FAIL] affinity={:#x} CPU_ON={} observed_up={} last_state={} not confirmed OFF; physical pages retained at {:#x}",target,result,seen_up,last,phys).ok()?;
            return None;
        }
        Ok(sent) => sent,
    };
    #[cfg(not(feature = "arm-secondary-mmu-probe"))]
    let _ = ipi_sent;
    #[cfg(feature = "arm-secondary-mmu-probe")]
    {
        roots.powered_off()?;
        // After the AP has retired, drop the active BSP matching alias too.
        unsafe {
            if discard_initial_handshake_alias(HANDSHAKE_BSP_VA).is_none()
                || _kernel_mmu
                    .unmap_secondary_handshake(HANDSHAKE_BSP_VA, phys + 2 * PAGE_SIZE)
                    .is_none()
            {
                return None;
            }
        }
        if translate(HANDSHAKE_BSP_VA, Probe::El1Read).is_some() {
            return None;
        }
        drop(roots);
    }
    let snapshot = unsafe {
        if cache_transfer(va, 2 * PAGE_SIZE, false).is_none() {
            pool.free_contiguous(arena, PAGES);
            return None;
        }
        ptr::read_volatile(context)
    };
    pool.free_contiguous(arena, PAGES);
    if pool.available_memory() != baseline {
        return None;
    }
    #[cfg(not(feature = "arm-secondary-mmu-probe"))]
    let sender = 0;
    validate_snapshot(
        &snapshot, result, ipi_sent, target, phys, stack_top, cookie, gic, sender, uart,
    )
}

#[allow(clippy::too_many_arguments)]
#[cfg(feature = "arm-secondary-async-irq-probe")]
fn async_irq_witness(snapshot: &Context, count: u64) -> bool {
    snapshot.async_irq_mode == 1
        && snapshot.async_irq_count == count
        && snapshot.async_irq_regs_verified == count
        && if count == 0 {
            snapshot.async_irq_spsr == 0
                && snapshot.async_irq_sp == 0
                && snapshot.async_irq_tpidr == 0
        } else {
            snapshot.async_irq_spsr & 0x8f == 5
                && snapshot.async_irq_sp == secondary_mmu::STACK_TOP_HIGH as u64 - 256
                && snapshot.async_irq_tpidr == secondary_mmu::CONTEXT_HIGH as u64
        }
}

#[cfg(feature = "arm-secondary-rust-service-probe")]
fn rust_service_witness(snapshot: &Context, accepted: u64, rejected: u64) -> bool {
    snapshot.rust_entry_checks == 1
        && snapshot.rust_calls == accepted
        && snapshot.rust_rejects == rejected
        && (secondary_compute::COMPUTE_HIGH..secondary_compute::COMPUTE_HIGH + PAGE_SIZE)
            .contains(&(snapshot.rust_compute_entry as usize))
        && if accepted == 0 {
            snapshot.rust_observed_pc == 0
        } else {
            (secondary_compute::COMPUTE_HIGH..secondary_compute::COMPUTE_HIGH + PAGE_SIZE)
                .contains(&(snapshot.rust_observed_pc as usize))
        }
}

fn validate_snapshot(
    snapshot: &Context,
    result: i32,
    #[allow(unused_variables)] ipi_sent: bool,
    target: u64,
    phys: usize,
    stack_top: usize,
    cookie: u64,
    gic: SecondaryGic,
    #[allow(unused_variables)] sender: u64,
    uart: &mut impl Write,
) -> Option<()> {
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
    {
        writeln!(uart,"[ARM-SECONDARY-FAIL] affinity={:#x} CPU_ON={} state={:#x} el={:#x} sctlr={:#x} seen={:#x} sp={:#x} tpidr={:#x} enable={:#x}/{:#x} token={:#x} ticks={} ctl={:#x} esr={:#x} far={:#x} off={:#x}",target,result,snapshot.state,snapshot.observed_el,snapshot.observed_sctlr,snapshot.observed_affinity,snapshot.observed_sp,snapshot.observed_tpidr,snapshot.enabled_before,snapshot.enabled_after,snapshot.token,snapshot.elapsed,snapshot.timer_ctl,snapshot.esr,snapshot.far,snapshot.off_result).ok()?;
        return None;
    }
    #[cfg(feature = "arm-secondary-mmu-probe")]
    {
        let token_id = snapshot.ipi_token & if gic.kind == 2 { 0x3ff } else { 0x00ff_ffff };
        let mci = (1 << 0) | (1 << 2) | (1 << 12);
        #[cfg(feature = "arm-secondary-async-irq-probe")]
        {
            if !async_irq_witness(snapshot, snapshot.mailbox_rounds.max(1) + 1) {
                writeln!(uart,"[ARM-SECONDARY-FAIL] AP async IRQ affinity={:#x} count={} registers={} SPSR={:#x} SP={:#x} TPIDR={:#x}",target,snapshot.async_irq_count,snapshot.async_irq_regs_verified,snapshot.async_irq_spsr,snapshot.async_irq_sp,snapshot.async_irq_tpidr).ok()?;
                return None;
            }
            writeln!(uart,"[Green Tea] ARM AP async IRQ affinity={:#x}: {} actual EL1h vector IRQs, DAIF.I unmasked on entry, 31 GPR saved/restored, high SP/TPIDR verified",target,snapshot.async_irq_count).ok()?;
        }
        #[cfg(feature = "arm-secondary-rust-service-probe")]
        {
            if !rust_service_witness(snapshot, snapshot.mailbox_rounds, 0) {
                writeln!(uart,"[ARM-SECONDARY-FAIL] AP Rust service affinity={:#x} accepted={} rejected={} checks={} PC={:#x}",target,snapshot.rust_calls,snapshot.rust_rejects,snapshot.rust_entry_checks,snapshot.rust_observed_pc).ok()?;
                return None;
            }
            writeln!(uart,"[Green Tea] ARM AP Rust service affinity={:#x}: {} actual high-half no_std Rust command calls, callee PC={:#x}, isolated RX page/rights verified",target,snapshot.rust_calls,snapshot.rust_observed_pc).ok()?;
        }
        if !ipi_sent
            || snapshot.ap_checks != 0x3f
            || snapshot.observed_low != snapshot.ap_low
            || snapshot.observed_high != snapshot.ap_high
            || snapshot.observed_tcr != snapshot.ap_tcr
            || snapshot.observed_mair != snapshot.ap_mair
            || snapshot.observed_ap_sctlr & mci != mci
            || snapshot.after_ap_sctlr & mci != 0
            || snapshot.observed_high_sp != secondary_mmu::STACK_TOP_HIGH as u64
            || snapshot.observed_high_tpidr != secondary_mmu::CONTEXT_HIGH as u64
            || (snapshot.observed_high_pc as usize) < secondary_mmu::CODE_HIGH
            || (snapshot.observed_high_pc as usize) >= secondary_mmu::CODE_HIGH + 2 * PAGE_SIZE
            || token_id != 1
            || snapshot.ipi_elapsed == 0
            || snapshot.ipi_elapsed >= snapshot.ipi_wait_ticks
            || (gic.kind == 2 && (snapshot.ipi_token >> 10) & 7 != sender)
        {
            writeln!(uart,"[ARM-SECONDARY-FAIL] AP MMU/IPI checks={:#x} sent={} roots={:#x}/{:#x} sctlr={:#x}/{:#x} pc/sp/tpidr={:#x}/{:#x}/{:#x} ipi={:#x} ticks={}",snapshot.ap_checks,ipi_sent,snapshot.observed_low,snapshot.observed_high,snapshot.observed_ap_sctlr,snapshot.after_ap_sctlr,snapshot.observed_high_pc,snapshot.observed_high_sp,snapshot.observed_high_tpidr,snapshot.ipi_token,snapshot.ipi_elapsed).ok()?;
            return None;
        }
        writeln!(uart,"[Green Tea] ARM AP virtual affinity={:#x}: independent TTBR0/TTBR1, high RX PC/stack/TPIDR, AT guard and EL0 denial; GICv{} directed SGI1 ACK/EOI, token={:#x}, private roots reclaimed; roots={:#x}/{:#x} pc/sp/tpidr={:#x}/{:#x}/{:#x} ipi_ticks={}",target,gic.kind,snapshot.ipi_token,snapshot.observed_low,snapshot.observed_high,snapshot.observed_high_pc,snapshot.observed_high_sp,snapshot.observed_high_tpidr,snapshot.ipi_elapsed).ok()?;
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
    #[cfg(feature = "arm-secondary-rust-service-probe")]
    secondary_compute::validate_image(entries)?;
    #[cfg(feature = "arm-secondary-el0-probe")]
    secondary_el0::validate_image(entries)?;
    #[cfg(feature = "arm-secondary-el0-timer-probe")]
    secondary_el0_timer::validate_image(entries)?;
    #[cfg(feature = "arm-secondary-el0-alt-probe")]
    secondary_el0_alt::validate_image(entries)?;

    #[cfg(feature = "arm-secondary-fanout-probe")]
    return secondary_fanout::prove(
        topology, method, version, entry, gic, entries, dtb_lo, dtb_hi, uart_phys, mmu, pool, hhdm,
        uart,
    );
    #[cfg(not(feature = "arm-secondary-fanout-probe"))]
    {
        let before = pool.available_memory();
        let mut count = 0;
        for target in topology.secondaries() {
            let local = gic_local(target, gic, entries, dtb_lo, dtb_hi, uart_phys, mmu)?;
            #[cfg(feature = "arm-secondary-mmu-probe")]
            if count == 0 {
                secondary_mmu::prove_oom(
                    pool,
                    hhdm,
                    entry,
                    secondary_entry::extent().1 - secondary_entry::extent().0,
                    gic,
                    local,
                )?;
                writeln!(uart,"[Green Tea] ARM AP temporary roots: bounded child PMM OOM rollback, borrowed pages retained, no remote publication OK").ok()?;
            }
            qualify_one(method, target, entry, gic, local, pool, hhdm, mmu, uart)?;
            count += 1;
        }
        if count != topology.count() - 1 || pool.available_memory() != before {
            return None;
        }
        writeln!(uart,"[Green Tea] ARM PSCI secondary proof: powered on/off={} firmware={:#x} conduit={:?}; local timer ACK/EOI and exact PMM reclaim; BSP-only runtime",count,version,method).ok()
    }
}
