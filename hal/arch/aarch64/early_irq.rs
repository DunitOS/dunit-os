//! Native architected virtual timer delivery on an exclusively owned boot
//! CPU. No interrupts are exposed to EL0 or scheduled tasks yet. Only the
//! firmware-described timer is enabled; never guess an interrupt controller.
#[path = "irq_dt.rs"]
mod irq_dt;
use crate::arch::{
    local_irq,
    vectors::{self, ExceptionFrame},
};
use core::{
    arch::asm,
    fmt::Write,
    sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
};
pub(super) use irq_dt::{discover, Config};
#[cfg(feature = "arm-secondary-probe")]
pub(super) use irq_dt::SecondaryGic;
use irq_dt::{Kind, DIST, DIST_ID, LOCAL, SGI};
const CTLR: usize = 0;
const TYPER: usize = 4;
const IGROUP: usize = 0x80;
const ISENABLE: usize = 0x100;
const ICENABLE: usize = 0x180;
const ICPENDING: usize = 0x280;
const ICACTIVE: usize = 0x380;
const IPRIORITY: usize = 0x400;
const ICFGR: usize = 0xc00;
const GICR_TYPER: usize = 8;
const GICR_WAKER: usize = 0x14;
const GICC_PMR: usize = 4;
const GICC_BPR: usize = 8;
const GICC_IAR: usize = 0xc;
const GICC_EOIR: usize = 0x10;
const NONE: u32 = u32::MAX;
static CONTROLLER: AtomicU32 = AtomicU32::new(0);
static TIMER_INTID: AtomicU32 = AtomicU32::new(NONE);
static COUNT: AtomicU32 = AtomicU32::new(0);
static LAST_TICK: AtomicU64 = AtomicU64::new(0);
static ERROR: AtomicU32 = AtomicU32::new(NONE);
static FATAL: AtomicBool = AtomicBool::new(false);

// All addresses below correspond to checked Device-nGnRnE EL1 mappings.
// Each supported register stays in one of Config::pages's exact pages.
unsafe fn read(base: usize, off: usize) -> u32 {
    debug_assert!(off % 4 == 0 && off <= 4092);
    core::ptr::read_volatile((base + off) as *const u32)
}
unsafe fn write(base: usize, off: usize, value: u32) {
    debug_assert!(off % 4 == 0 && off <= 4092);
    core::ptr::write_volatile((base + off) as *mut u32, value)
}
unsafe fn barrier() {
    asm!("dsb sy", "isb", options(nostack));
}

// A single raw register boundary supplies both clocksource and clockevent.
use crate::arch::timer::{counter, disable as stop_timer, frequency, program_compare as arm_timer};
use crate::clock::{self, arm as arm_clock, arm_wait, timebase};
fn wait_clear(mut condition: impl FnMut() -> bool) -> bool {
    let start = counter();
    let budget = frequency().max(1);
    // Both elapsed hardware count and a hard bound apply, even if an unusual
    // firmware timer has been stopped. Never claim a successful handoff on timeout.
    for _ in 0..5_000_000 {
        if condition() {
            return true;
        }
        if counter().wrapping_sub(start) >= budget {
            return false;
        }
        local_irq::relax();
    }
    false
}

unsafe fn mask_spis() -> Option<()> {
    let t = read(DIST, TYPER);
    if t == u32::MAX {
        return None;
    }
    // Standard intids only (up to 1019). Disable forwarding for every SPI
    // register word. Leave secure-only lines inaccessible to nonsecure EL1.
    let groups = ((t & 0x1f) + 1).min(32) as usize;
    for n in 1..groups {
        let mask = if n == 31 { 0x0fff_ffff } else { u32::MAX };
        write(DIST, ICENABLE + n * 4, mask);
    }
    barrier();
    Some(())
}
unsafe fn configure_local(base: usize, irq: u32, group1: bool) -> Option<()> {
    if !(16..32).contains(&irq) {
        return None;
    }
    let bit = 1u32 << irq;
    // No other local interrupts are registered. SGIs may be architecturally
    // enabled/read-as-one on GICv2; they are unused by this single CPU.
    write(base, ICENABLE, u32::MAX);
    barrier();
    if base == SGI && !wait_clear(|| read(LOCAL, CTLR) & (1 << 3) == 0) {
        return None;
    }
    write(base, ICPENDING, bit);
    write(base, ICACTIVE, bit);
    let groups = read(base, IGROUP);
    write(
        base,
        IGROUP,
        if group1 { groups | bit } else { groups & !bit },
    );
    let config = ICFGR + 4; // PPI16..31
    let shift = (irq - 16) * 2;
    write(base, config, read(base, config) & !(2 << shift)); // level
    let reg = IPRIORITY + irq as usize / 4 * 4;
    let shift = irq % 4 * 8;
    write(
        base,
        reg,
        (read(base, reg) & !(0xff << shift)) | (0x80 << shift),
    );
    barrier();
    if (read(base, config) & (2 << ((irq - 16) * 2))) != 0 {
        return None;
    }
    write(base, ISENABLE, bit);
    barrier();
    (read(base, ISENABLE) & bit != 0).then_some(())
}

unsafe fn init_v2(irq: u32) -> Option<()> {
    if (read(DIST, 0xfe8) >> 4) & 0xf != 2 {
        return None;
    }
    let typer = read(DIST, TYPER);
    // The early path intentionally supports only the single-security-state
    // QEMU virt GICv2. Do not steal secure, firmware-owned Group0 interrupts.
    if typer == u32::MAX || typer & (1 << 10) != 0 {
        return None;
    }
    write(LOCAL, CTLR, 0);
    write(DIST, CTLR, 0);
    barrier();
    mask_spis()?;
    configure_local(DIST, irq, false)?;
    write(LOCAL, GICC_PMR, 0xff);
    write(LOCAL, GICC_BPR, 0);
    write(DIST, CTLR, 1);
    write(LOCAL, CTLR, 1); // Group0, EOI mode 0, IRQ not FIQ
    barrier();
    (read(DIST, CTLR) & 1 != 0 && read(LOCAL, CTLR) & 1 != 0).then_some(())
}
unsafe fn init_v3(irq: u32) -> Option<()> {
    if !matches!((read(DIST_ID, 0xfe8) >> 4) & 0xf, 3 | 4) {
        return None;
    }
    let mpidr: u64;
    asm!("mrs {}, MPIDR_EL1", out(reg)mpidr, options(nomem,nostack));
    let affinity = ((mpidr >> 8) & 0xff00_0000) | (mpidr & 0x00ff_ffff);
    // Only the first RD frame is mapped for early bootstrap. Do not bind a
    // redistributor belonging to another CPU, or guess its stride.
    let rd_typer =
        u64::from(read(LOCAL, GICR_TYPER)) | (u64::from(read(LOCAL, GICR_TYPER + 4)) << 32);
    if rd_typer == u64::MAX
        || rd_typer >> 32 != affinity
        || (rd_typer >> 27) & 0x1f != 0
        || read(DIST, TYPER) & (1 << 8) != 0
        || read(LOCAL, CTLR) & 1 != 0
    {
        return None;
    }

    let sre: u64;
    asm!("mrs {}, ICC_SRE_EL1", out(reg)sre, options(nomem,nostack));
    asm!("msr ICC_SRE_EL1, {}", "isb", in(reg)(sre|1), options(nostack));
    let actual: u64;
    asm!("mrs {}, ICC_SRE_EL1", out(reg)actual, options(nomem,nostack));
    if actual & 1 == 0 {
        return None;
    }
    asm!("msr ICC_IGRPEN1_EL1, xzr", "isb", options(nostack));

    // Disable forwarding without attempting to change the security model or
    // a previously enabled affinity-routing bit.
    let dctl = read(DIST, CTLR);
    // Limited early qualification: only a single security state. Do not
    // change DS or interpret secure/nonsecure aliases without a trusted
    // firmware security handoff.
    if dctl & (1 << 6) == 0 {
        return None;
    }
    let preserve = dctl & ((1 << 4) | (1 << 5) | (1 << 6));
    write(DIST, CTLR, preserve);
    barrier();
    if !wait_clear(|| read(DIST, CTLR) & (1 << 31) == 0) {
        return None;
    }
    mask_spis()?;
    write(LOCAL, GICR_WAKER, read(LOCAL, GICR_WAKER) & !(1 << 1));
    barrier();
    if !wait_clear(|| read(LOCAL, GICR_WAKER) & (1 << 2) == 0) {
        return None;
    }
    configure_local(SGI, irq, true)?;
    if !wait_clear(|| read(LOCAL, CTLR) & (1 << 3) == 0) {
        return None;
    }

    // Group1 is bit1 in the single security state; leave Group0 disabled.
    write(DIST, CTLR, preserve | (1 << 4) | 2);
    barrier();
    if !wait_clear(|| read(DIST, CTLR) & (1 << 31) == 0) || read(DIST, CTLR) & (1 << 4) == 0 {
        return None;
    }
    let ctl: u64;
    asm!("mrs {}, ICC_CTLR_EL1", out(reg)ctl, options(nomem,nostack));
    asm!("msr ICC_CTLR_EL1, {ctl}", "msr ICC_PMR_EL1, {pmr}",
         "msr ICC_BPR1_EL1, xzr", "msr ICC_IGRPEN1_EL1, {on}", "isb",
         ctl=in(reg)(ctl&!2),pmr=in(reg)0xffu64,on=in(reg)1u64,options(nostack));
    Some(())
}

/// IRQ entry called with a fully saved architectural frame by the EL1 vector
/// table. Acknowledge and deactivate exactly the same interrupt token.
#[no_mangle]
extern "C" fn green_tea_arm_irq_dispatch(frame: &mut ExceptionFrame) {
    // Heap/PMM ownership stays in EL1 task/boot context, even when a native
    // timer IRQ interrupts a shared allocator lock holder.
    let _no_heap = super::heap_runtime::HardIrqScope::enter();
    let ctl = CONTROLLER.load(Ordering::Acquire);
    let token: u32 = unsafe {
        match ctl {
            2 => read(LOCAL, GICC_IAR),
            3 => {
                let v: u64;
                asm!("mrs {}, ICC_IAR1_EL1", out(reg)v, options(nostack));
                v as u32
            }
            _ => {
                frame.spsr |= 1 << 7;
                ERROR.store(NONE - 1, Ordering::Release);
                return;
            }
        }
    };
    let id = token & if ctl == 2 { 0x3ff } else { 0x00ff_ffff };
    let expected = TIMER_INTID.load(Ordering::Relaxed);
    let mut valid = false;
    if id == expected {
        // The hardware's ISTATUS and ENABLE must both be true.
        let expired = crate::arch::timer::expired();
        unsafe {
            stop_timer();
        }
        valid = expired;
    }
    unsafe {
        barrier();
        // 1020..1023 are architecturally special interrupt IDs: no EOI.
        // This bootstrap enables no extended IDs.
        if id < 1020 {
            if ctl == 2 {
                write(LOCAL, GICC_EOIR, token);
            } else {
                asm!("msr ICC_EOIR1_EL1, {}",in(reg)u64::from(token),options(nostack));
            }
        }
        barrier();
    }
    if valid {
        let arrived = counter();
        match arm_wait::on_event().unwrap_or_else(|| arm_clock::on_timer_event(arrived)) {
            arm_clock::TimerAction::Stop => {}
            arm_clock::TimerAction::Rearm(next) => unsafe {
                arm_timer(next);
            },
            arm_clock::TimerAction::Invalid => {
                ERROR.store(NONE - 2, Ordering::Release);
                frame.spsr |= 1 << 7;
                return;
            }
        }
        LAST_TICK.store(arrived, Ordering::Relaxed);
        COUNT.fetch_add(1, Ordering::Release);
    } else {
        ERROR.store(id, Ordering::Release);
        // Unknown IRQ, spurious or incorrect timer status: don't reopen an
        // unhandled level-triggered source and spin forever in the exception.
        frame.spsr |= 1 << 7;
    }
}

#[no_mangle]
extern "C" fn green_tea_arm_exception_fatal(frame: &ExceptionFrame) -> ! {
    if !FATAL.swap(true, Ordering::AcqRel) {
        // VBAR installation occurs only after the UART mapping is checked.
        let mut uart = unsafe { super::early_uart::mapped() };
        let _ = writeln!(
            uart,
            "[ARM-EXCEPTION] ESR={:#x} FAR={:#x} ELR={:#x} SPSR={:#x}",
            frame.esr, frame.far, frame.elr, frame.spsr
        );
    }
    unsafe { local_irq::park_forever() }
}

/// Qualify three *real* interrupts; each is programmed as an independent
/// one-shot and EOI'ed before arming another. No fabricated polling success.
pub(super) fn prove(config: Config, uart: &mut impl Write) -> Option<()> {
    if local_irq::enabled() {
        return None;
    }
    unsafe {
        if let Err((spsel, features, addr, vbar)) = vectors::install() {
            writeln!(uart,"[ARM-IRQ-FAIL] exception vectors: spsel={:#x} features={:#x} addr={:#x} vbar={:#x}",spsel,features,addr,vbar).ok()?;
            return None;
        }
        stop_timer();
        TIMER_INTID.store(config.timer_intid, Ordering::Relaxed);
        match config.kind {
            Kind::V2 => {
                if init_v2(config.timer_intid).is_none() {
                    writeln!(uart,"[ARM-IRQ-FAIL] GICv2 init: pidr2={:#x} typer={:#x} dctl={:#x} cctl={:#x} enabled={:#x} config={:#x}",
                        read(DIST,0xfe8),read(DIST,TYPER),read(DIST,CTLR),read(LOCAL,CTLR),read(DIST,ISENABLE),read(DIST,ICFGR+4)).ok()?;
                    return None;
                }
                CONTROLLER.store(2, Ordering::Release);
            }
            Kind::V3 => {
                if init_v3(config.timer_intid).is_none() {
                    writeln!(uart,"[ARM-IRQ-FAIL] GICv3 init: pidr2={:#x} typer={:#x} dctl={:#x} rd_typer={:#x}:{:#x} waker={:#x}",
                        read(DIST_ID,0xfe8),read(DIST,TYPER),read(DIST,CTLR),read(LOCAL,GICR_TYPER+4),read(LOCAL,GICR_TYPER),read(LOCAL,GICR_WAKER)).ok()?;
                    return None;
                }
                CONTROLLER.store(3, Ordering::Release);
            }
        }
    }
    let kind = if config.kind == Kind::V2 { 2 } else { 3 };
    writeln!(
        uart,
        "[Green Tea] ARM IRQ armed: GICv{} timer_intid={}",
        kind, config.timer_intid
    )
    .ok()?;
    let freq = frequency();
    if freq < 100 {
        return None;
    }
    let interval = freq / 50; // nominally 20ms
    for previous in 0..3 {
        let start = counter();
        let target = timebase::checked_compare(start, interval)?;
        let deadline = timebase::checked_compare(start, freq)?;
        unsafe {
            arm_timer(target);
        }
        // First pass tests the normal architectural mask primitives as well.
        let restored = if previous == 0 {
            unsafe {
                local_irq::enable();
            }
            for _ in 0..100_000_000 {
                if COUNT.load(Ordering::Acquire) != previous
                    || ERROR.load(Ordering::Acquire) != NONE
                    || counter() >= deadline
                {
                    break;
                }
                local_irq::relax();
            }
            unsafe {
                local_irq::disable();
            }
            true
        } else {
            unsafe { vectors::wait_probe(&COUNT, previous, deadline) }
        };
        unsafe {
            stop_timer();
        }
        let arrived = LAST_TICK.load(Ordering::Acquire);
        if !restored
            || COUNT.load(Ordering::Acquire) != previous + 1
            || ERROR.load(Ordering::Acquire) != NONE
            || arrived < target
            || arrived >= deadline
            || local_irq::enabled()
        {
            let _ = writeln!(
                uart,
                "[ARM-IRQ-FAIL] count={} id={} arrived={} target={} restored={}",
                COUNT.load(Ordering::Relaxed),
                ERROR.load(Ordering::Relaxed),
                arrived,
                target,
                restored
            );
            return None;
        }
        writeln!(
            uart,
            "[Green Tea] ARM timer IRQ {} delta={} ticks",
            previous + 1,
            arrived - start
        )
        .ok()?;
    }
    // With timer stopped and all other lines masked, park safely. Context
    // switching and a scheduler's lost-wakeup semantics remain separate.
    unsafe {
        stop_timer();
        local_irq::disable();
    }
    writeln!(
        uart,
        "[Green Tea] ARM IRQ online: 3 ACK/EOI, register preservation verified; no EL0 session"
    )
    .ok()
}

/// Private test-only deadline. Existing detached qualification callers may
/// use a whole-session deadline; the ordinary registered static runner
/// uses a distinct watchdog for each actual EL0 entry.
#[cfg(feature = "arm-el0-probe")]
pub(super) struct Watchdog {
    before: u32,
}
#[cfg(feature = "arm-el0-probe")]
impl Watchdog {
    pub(super) const ENTRY_LIMIT_NS:u64=250_000_000;

    /// Called only at the final checked HAL entry boundary. A short SVC
    /// releases this timer before kernel service work, while a nonreturning
    /// user slice still has its original 250 ms maximum. The job-wide
    /// absolute deadline is also enforced using checked raw-tick conversion.
    pub(super) fn arm_entry(overall:clock::Deadline)->Option<EntryWatchdog>{
        let started_ns=arm_clock::now()?;
        let due_ns=started_ns.checked_add(Self::ENTRY_LIMIT_NS)?.min(overall.at_ns());
        if due_ns<=started_ns{return None;}
        let compare=arm_clock::deadline_compare(clock::Deadline::at(due_ns))?;
        Some(EntryWatchdog { timer:Self::arm_at(compare)?,started_ns,due_ns })
    }

    pub(super) fn arm() -> Option<Self> {
        let freq = frequency();
        if freq < 4 {
            return None;
        }
        let when = timebase::checked_compare(counter(), freq / 4)?;
        Self::arm_at(when)
    }

    /// Exclusive short private execution slice, converted from the same
    /// monotonic absolute deadline as other ARM clockevents. A real GIC ACK
    /// is still necessary before treating the slice as preempted.
    pub(super) fn arm_slice(ms: u64) -> Option<Self> {
        if !(1..=250).contains(&ms) {
            return None;
        }
        let when = arm_clock::deadline_compare(clock::Deadline::after_ms(ms))?;
        Self::arm_at(when)
    }

    fn arm_at(when: u64) -> Option<Self> {
        let ctl = CONTROLLER.load(Ordering::Acquire);
        if local_irq::enabled()
            || arm_wait::active()
            || arm_clock::periodic_active()
            || !matches!(ctl, 2 | 3)
            || ERROR.load(Ordering::Acquire) != NONE
        {
            return None;
        }
        let before = COUNT.load(Ordering::Acquire);
        unsafe {
            arm_timer(when);
        }
        Some(Self { before })
    }

    /// The lower EL IRQ vector has already returned to the trusted kernel
    /// root and masked IRQs. Reuse the real controller acknowledgement/EOI
    /// path. Do not claim timeout solely from an unverified trap reason.
    pub(super) fn consume_irq(&self, frame: &mut ExceptionFrame) -> Option<()> {
        if local_irq::enabled() {
            return None;
        }
        green_tea_arm_irq_dispatch(frame);
        (COUNT.load(Ordering::Acquire) == self.before.checked_add(1)?
            && ERROR.load(Ordering::Acquire) == NONE)
            .then_some(())
    }
}
/// The actual per-entry timer guard; dropping it quiesces the hardware
/// through Watchdog::drop. Only a genuine GIC ACK/EOI at/after the recorded
/// monotonic deadline may be called a user-entry watchdog timeout.
#[cfg(feature="arm-el0-probe")]
pub(super) struct EntryWatchdog {
    timer:Watchdog,
    pub(super) started_ns:u64,
    pub(super) due_ns:u64,
}
#[cfg(feature="arm-el0-probe")]
impl EntryWatchdog {
    pub(super) fn consume_irq(&self,frame:&mut ExceptionFrame)->Option<u64>{
        self.timer.consume_irq(frame)?;
        let observed=arm_clock::now()?;
        (observed>=self.due_ns).then_some(observed)
    }
}

fn quiesce_timer() {
    // IRQs must be masked in the owned boot translation root. Stop the
    // level source and clear a late latched timer expiry.
    assert!(!local_irq::enabled());
    unsafe {
        stop_timer();
        barrier();
        let intid = TIMER_INTID.load(Ordering::Relaxed);
        if let Some(bit) = 1u32.checked_shl(intid) {
            let base = match CONTROLLER.load(Ordering::Acquire) {
                2 => DIST,
                3 => SGI,
                _ => return,
            };
            write(base, ICPENDING, bit);
            barrier();
        }
    }
}
#[cfg(feature = "arm-el0-probe")]
impl Drop for Watchdog {
    fn drop(&mut self) {
        quiesce_timer();
    }
}
struct ClockProbeGuard;
impl Drop for ClockProbeGuard {
    fn drop(&mut self) {
        unsafe {
            local_irq::disable();
        }
        quiesce_timer();
        arm_clock::cancel_periodic();
    }
}

/// Clocksource progress independent of routed timer interrupts, and real
/// deadline/periodic clockevent proof. Called after the GIC one-shot test
/// and before optional EL0 watchdog (no competing owners).
pub(super) fn prove_clock(uart: &mut impl Write) -> Option<()> {
    if local_irq::enabled() || ERROR.load(Ordering::Acquire) != NONE {
        return None;
    }
    let _retire = ClockProbeGuard;
    let frequency = arm_clock::frequency()?;
    let resolution = arm_clock::resolution_ns()?;
    if !clock::is_high_resolution() || clock::realtime().is_some() {
        return None;
    }
    writeln!(
        uart,
        "[Green Tea] ARM clocksource=cntvct frequency={}Hz resolution_ns={}",
        frequency, resolution
    )
    .ok()?;
    let base_count = COUNT.load(Ordering::Acquire);
    let begun = clock::monotonic_ns();
    let deadline = clock::Deadline::after_ms(3);
    let mut prev = begun;
    for _ in 0..10_000_000 {
        let now = clock::monotonic_ns();
        if now < prev {
            return None;
        }
        prev = now;
        if deadline.expired() {
            break;
        }
        local_irq::relax();
    }
    if !deadline.expired()
        || prev < begun
        || COUNT.load(Ordering::Acquire) != base_count
        || clock::monotonic_ticks() < begun / timebase::COMPAT_TICK_NS
    {
        return None;
    }
    writeln!(
        uart,
        "[Green Tea] ARM monotonic IRQ-off deadline elapsed_ns={} deliveries unchanged",
        clock::monotonic_ns().checked_sub(begun)?
    )
    .ok()?;

    let deadline = clock::Deadline::after_ms(7);
    let compare = arm_clock::deadline_compare(deadline)?;
    let stop = timebase::checked_compare(counter(), frequency)?;
    unsafe {
        arm_timer(compare);
    }
    if crate::arch::timer::compare() != compare {
        return None;
    }
    if !unsafe { vectors::wait_probe(&COUNT, base_count, stop) }
        || COUNT.load(Ordering::Acquire) != base_count.checked_add(1)?
        || LAST_TICK.load(Ordering::Acquire) < compare
        || !deadline.expired()
        || ERROR.load(Ordering::Acquire) != NONE
    {
        return None;
    }
    unsafe {
        stop_timer();
    }
    writeln!(
        uart,
        "[Green Tea] ARM monotonic deadline compare IRQ fired at/after absolute deadline"
    )
    .ok()?;

    let base_count = COUNT.load(Ordering::Acquire);
    let first = arm_clock::start_periodic(5)?;
    unsafe {
        arm_timer(first);
    }
    // Intentionally delay IRQ delivery for >3 nominal periods. Elapsed
    // periods must not be reported as synthetic GIC interrupts.
    let held = clock::Deadline::after_ms(35);
    for _ in 0..100_000_000 {
        if held.expired() {
            break;
        }
        local_irq::relax();
    }
    if !held.expired() || COUNT.load(Ordering::Acquire) != base_count {
        return None;
    }
    let finish = clock::Deadline::after_ms(1000);
    let expected_count = base_count.checked_add(5)?;
    unsafe {
        local_irq::enable();
    }
    for _ in 0..100_000_000 {
        if COUNT.load(Ordering::Acquire) >= expected_count
            || ERROR.load(Ordering::Acquire) != NONE
            || finish.expired()
        {
            break;
        }
        local_irq::relax();
    }
    unsafe {
        local_irq::disable();
        stop_timer();
    }
    let report = arm_clock::finish_periodic()?;
    if report.delivered != 5
        || COUNT.load(Ordering::Acquire) != expected_count
        || report.coalesced < 2
        || report.periods != u64::from(report.delivered) + report.coalesced
        || report.last_compare <= report.origin
        || LAST_TICK.load(Ordering::Acquire) < report.last_compare
        || ERROR.load(Ordering::Acquire) != NONE
    {
        return None;
    }
    writeln!(uart,"[Green Tea] ARM periodic {}Hz deliveries={} elapsed_periods={} coalesced={}; phase preserved",
        clock::TICKS_PER_SECOND,report.delivered,report.periods,report.coalesced).ok()?;
    writeln!(
        uart,
        "[Green Tea] ARM clock/deadline/periodic proof complete; no scheduler"
    )
    .ok()
}

struct DeadlineProbeGuard;
impl Drop for DeadlineProbeGuard {
    fn drop(&mut self) {
        unsafe {
            local_irq::disable();
        }
        quiesce_timer();
        let _ = arm_wait::retire();
    }
}

/// Exclusive finite private session with multiple deadline registrations.
/// Both execution quanta and blocked tasks share the same actual hardware
/// comparator and registry; there is never a competing Watchdog owner.
#[cfg(feature = "arm-el0-probe")]
pub(super) struct WaitTimer {
    initial_count: u32,
    active: bool,
}
#[cfg(feature = "arm-el0-probe")]
impl WaitTimer {
    pub(super) fn begin() -> Option<Self> {
        if local_irq::enabled()
            || ERROR.load(Ordering::Acquire) != NONE
            || !matches!(CONTROLLER.load(Ordering::Acquire), 2 | 3)
        {
            return None;
        }
        arm_wait::begin()?;
        quiesce_timer();
        Some(Self {
            initial_count: COUNT.load(Ordering::Acquire),
            active: true,
        })
    }

    /// Program the earliest live registration (or stop if empty). A
    /// deadline which crossed while IRQs were masked gets a next-tick
    /// compare, not a synthetic completion.
    pub(super) fn program(&self) -> Option<bool> {
        program_wait_queue().map(|next| next.is_some())
    }

    pub(super) fn consume_irq(&self, frame: &mut ExceptionFrame) -> Option<()> {
        if local_irq::enabled() {
            return None;
        }
        let before = COUNT.load(Ordering::Acquire);
        green_tea_arm_irq_dispatch(frame);
        (COUNT.load(Ordering::Acquire) == before.checked_add(1)?
            && ERROR.load(Ordering::Acquire) == NONE)
            .then_some(())
    }

    /// No runnable private task. Wait in the boot root, using the existing
    /// bounded interrupt qualification path, and prove a real IRQ arrived.
    /// This is not a production scheduler idle loop.
    pub(super) fn wait_irq(&self) -> Option<()> {
        if !self.program()? || local_irq::enabled() {
            return None;
        }
        let before = COUNT.load(Ordering::Acquire);
        let timeout = timebase::checked_compare(counter(), frequency())?;
        (unsafe { vectors::wait_probe(&COUNT, before, timeout) }
            && !local_irq::enabled()
            && COUNT.load(Ordering::Acquire) == before.checked_add(1)?
            && ERROR.load(Ordering::Acquire) == NONE)
            .then_some(())
    }

    pub(super) fn finish(mut self) -> Option<u32> {
        quiesce_timer();
        let drained = arm_wait::retire()?;
        self.active = false;
        drained.then(|| {
            COUNT
                .load(Ordering::Acquire)
                .checked_sub(self.initial_count)
        })?
    }
}
#[cfg(feature = "arm-el0-probe")]
impl Drop for WaitTimer {
    fn drop(&mut self) {
        if self.active {
            quiesce_timer();
            let _ = arm_wait::retire();
        }
    }
}

fn program_wait_queue() -> Option<Option<u64>> {
    // IRQ masked, boot translation root, no other timer owner.
    quiesce_timer();
    match arm_wait::rearm()? {
        arm_clock::TimerAction::Stop => Some(None),
        arm_clock::TimerAction::Rearm(compare) => {
            unsafe {
                arm_timer(compare);
            }
            (crate::arch::timer::compare() == compare).then_some(Some(compare))
        }
        arm_clock::TimerAction::Invalid => None,
    }
}

fn register_wait(token: u64, deadline_ns: u64) -> Option<u64> {
    let arm_wait::Admission::Registered(generation) = arm_wait::register(
        arm_wait::Wait { token, deadline_ns },
        arm_wait::checkpoint()?,
    )?
    else {
        return None;
    };
    Some(generation)
}

fn observe_ready(token: u64, generation: u64, deadline_ns: u64) -> Option<()> {
    let event = arm_wait::take_ready()?;
    (event.entry.token == token
        && event.generation == generation
        && event.entry.deadline_ns == deadline_ns
        && clock::monotonic_ns() >= deadline_ns)
        .then_some(())
}

/// Native scheduler-independent registration/clockevent owner qualification.
/// A real GIC delivery is required for every completed batch; no Process or
/// idle scheduler is synthesized. The two equal deadlines preserve FIFO,
/// a cancelled earliest deadline cannot complete, and an older notification
/// checkpoint cannot park. All proof storage is bounded and pre-reserved.
pub(super) fn prove_deadline_queue(uart: &mut impl Write) -> Option<()> {
    if local_irq::enabled() || ERROR.load(Ordering::Acquire) != NONE {
        return None;
    }
    arm_wait::begin()?;
    let _retire = DeadlineProbeGuard;
    let base_count = COUNT.load(Ordering::Acquire);
    let begun = clock::monotonic_ns();
    let earlier = begun.checked_add(50_000_000)?;
    let first = begun.checked_add(160_000_000)?;
    let last = begun.checked_add(400_000_000)?;

    let checkpoint = arm_wait::checkpoint()?;
    arm_wait::notify()?;
    if arm_wait::register(
        arm_wait::Wait {
            token: 99,
            deadline_ns: last,
        },
        checkpoint,
    )? != arm_wait::Admission::Retry
        || arm_wait::register(
            arm_wait::Wait {
                token: 99,
                deadline_ns: begun,
            },
            arm_wait::checkpoint()?,
        )? != arm_wait::Admission::Retry
    {
        return None;
    }

    // Program a later deadline first; introducing a closer deadline must
    // move the genuine hardware compare earlier. Cancellation then moves
    // it back to the earliest *live* deadline.
    let g_last = register_wait(3, last)?;
    let original_compare = program_wait_queue()??;
    let g_first = register_wait(1, first)?;
    let g_equal = register_wait(2, first)?;
    let g_cancel = register_wait(1, earlier)?; // same token, distinct generation
    let cancelled_compare = program_wait_queue()??;
    if cancelled_compare >= original_compare {
        return None;
    }

    // Force the earliest compare to expire while IRQs remain masked. Its
    // level source may already be pending in the GIC. Cancelling by exact
    // generation and quiescing before reprogramming must retire that expiry,
    // not deliver a stale wake to the identically named replacement.
    for _ in 0..100_000_000 {
        if crate::arch::timer::expired() {
            break;
        }
        local_irq::relax();
    }
    let crossed = clock::monotonic_ns();
    if crossed < earlier
        || crossed >= first
        || !crate::arch::timer::expired()
        || arm_wait::take_ready().is_some()
        || COUNT.load(Ordering::Acquire) != base_count
        || !arm_wait::cancel(g_cancel)?
        || arm_wait::cancel(g_cancel)?
    {
        return None;
    }
    let first_compare = program_wait_queue()??;
    if first_compare <= cancelled_compare || first_compare >= original_compare {
        return None;
    }
    let timeout = timebase::checked_compare(counter(), frequency())?;
    if !unsafe { vectors::wait_probe(&COUNT, base_count, timeout) }
        || ERROR.load(Ordering::Acquire) != NONE
        || COUNT.load(Ordering::Acquire) != base_count.checked_add(1)?
        || LAST_TICK.load(Ordering::Acquire) < first_compare
    {
        return None;
    }
    observe_ready(1, g_first, first)?;
    observe_ready(2, g_equal, first)?;
    if arm_wait::take_ready().is_some() {
        return None;
    }
    let final_compare = crate::arch::timer::compare();
    if final_compare <= first_compare || arm_wait::cancel(g_first)? {
        return None;
    }
    if !unsafe { vectors::wait_probe(&COUNT, base_count.checked_add(1)?, timeout) }
        || ERROR.load(Ordering::Acquire) != NONE
        || COUNT.load(Ordering::Acquire) != base_count.checked_add(2)?
        || LAST_TICK.load(Ordering::Acquire) < final_compare
    {
        return None;
    }
    observe_ready(3, g_last, last)?;
    if arm_wait::take_ready().is_some()
        || !matches!(arm_wait::rearm()?, arm_clock::TimerAction::Stop)
    {
        return None;
    }
    quiesce_timer();
    if !arm_wait::retire()? {
        return None;
    }
    // A retired owner must not break the next private EL0 watchdog.
    writeln!(uart, "[Green Tea] ARM bounded wait queue: 2 GIC deliveries, 3 completions, no early/cancelled wake; FIFO, checkpoint, generation, rearm OK; no scheduler; masked expired compare cancelled").ok()
}
