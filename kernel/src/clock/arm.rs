//! ARM monotonic clocksource and checked clockevent planning. The GIC
//! acknowledges hardware events; this module neither schedules tasks nor
//! invents an IRQ for each elapsed period.
use super::{
    timebase::{self, Hertz, PeriodicSchedule},
    Deadline, TICKS_PER_SECOND,
};
use crate::{
    arch::{local_irq, timer},
    sync::{IrqSafeSpinLock, OnceCell},
};
use core::sync::atomic::{AtomicU64, Ordering};

struct ArmClock {
    origin: u64,
    rate: Hertz,
}
static CLOCK: OnceCell<ArmClock> = OnceCell::new();
static TICKS: AtomicU64 = AtomicU64::new(0);

/// Initialize from a moving architected hardware counter on the boot CPU.
/// There is no tick-count fallback pretending to be high-resolution time.
pub(crate) fn init() -> Option<()> {
    if CLOCK.get().is_some() {
        return Some(());
    }
    if local_irq::enabled() {
        return None;
    }
    let hz = timer::frequency();
    // CNTFRQ_EL0 architecturally holds a nonzero 32-bit frequency.
    if hz > u32::MAX as u64 {
        return None;
    }
    let rate = Hertz::new(hz)?;
    let origin = timer::counter();
    let mut moving = false;
    for _ in 0..100_000 {
        if timebase::extend_counter56(origin, 0, timer::counter()) != 0 {
            moving = true;
            break;
        }
        local_irq::relax();
    }
    if !moving {
        return None;
    }
    CLOCK.set(ArmClock { origin, rate }).ok()
}
pub(crate) fn resolution_ns() -> Option<u64> {
    Some(CLOCK.get()?.rate.resolution_ns())
}
pub(crate) fn frequency() -> Option<u64> {
    Some(CLOCK.get()?.rate.get())
}
pub(crate) fn now() -> Option<u64> {
    let clock = CLOCK.get()?;
    let sample = timer::counter();
    // Atomic extension never regresses on an older sample. On this stage
    // only one CPU is admitted; future AP clock synchronization is a
    // separate qualification, not assumed by this counter.
    let mut previous = TICKS.load(Ordering::Acquire);
    loop {
        let next = timebase::extend_counter56(clock.origin, previous, sample);
        match TICKS.compare_exchange_weak(previous, next, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return Some(clock.rate.ticks_to_ns(next)),
            Err(actual) => previous = actual,
        }
    }
}

/// Convert the shared absolute monotonic deadline to a raw timer compare.
/// Sample the counter after measuring remaining time, never round down,
/// and use a next-tick compare for an already expired deadline.
pub(crate) fn deadline_compare(deadline: Deadline) -> Option<u64> {
    let rate = CLOCK.get()?.rate;
    let remaining = deadline.remaining_ns();
    let raw = timer::counter();
    timebase::checked_compare(raw, rate.ns_to_ticks_ceil(remaining)?.max(1))
}

#[derive(Clone, Copy)]
struct PeriodicRun {
    schedule: PeriodicSchedule,
    limit: u32,
    delivered: u32,
    periods: u64,
    origin: u64,
    last_compare: u64,
}
static PERIODIC: IrqSafeSpinLock<Option<PeriodicRun>> = IrqSafeSpinLock::new(None);

pub(crate) struct PeriodicReport {
    pub(crate) delivered: u32,
    pub(crate) periods: u64,
    pub(crate) coalesced: u64,
    pub(crate) origin: u64,
    pub(crate) last_compare: u64,
}
pub(crate) enum TimerAction {
    Stop,
    Rearm(u64),
    Invalid,
}

/// Start a bounded 100Hz proof interval. A future owner may program its own
/// deadlines; no scheduler/IPC state is touched by this event mechanism.
/// Caller owns the timer, IRQs masked, no competing watchdog.
pub(crate) fn periodic_active() -> bool {
    PERIODIC.lock().is_some()
}

pub(crate) fn start_periodic(limit: u32) -> Option<u64> {
    if local_irq::enabled() || super::arm_wait::active() || !(1..=1_000_000).contains(&limit) {
        return None;
    }
    let mut state = PERIODIC.lock();
    if state.is_some() {
        return None;
    }
    let rate = CLOCK.get()?.rate;
    let origin = timer::counter();
    let events = Hertz::new(TICKS_PER_SECOND)?;
    let schedule = PeriodicSchedule::new(origin, rate, events)?;
    let first = schedule.next_deadline()?;
    timebase::checked_compare(origin, first.checked_sub(origin)?)?;
    *state = Some(PeriodicRun {
        schedule,
        limit,
        delivered: 0,
        periods: 0,
        origin,
        last_compare: first,
    });
    Some(first)
}

/// Called once, only after the hardware timer's genuine IRQ was acknowledged,
/// its level source disabled and its GIC EOI completed. No allocation, no
/// scheduler wakeup and no fake irq delivery for missed periods.
pub(crate) fn on_timer_event(raw: u64) -> TimerAction {
    let mut state = PERIODIC.lock();
    let Some(run) = state.as_mut() else {
        return TimerAction::Stop;
    }; // ordinary one-shot
    if run.delivered >= run.limit {
        return TimerAction::Invalid;
    }
    let Some(advance) = run.schedule.observe(raw) else {
        return TimerAction::Invalid;
    };
    let Some(periods) = run.periods.checked_add(advance.periods) else {
        return TimerAction::Invalid;
    };
    run.periods = periods;
    run.delivered += 1;
    if run.delivered == run.limit {
        return TimerAction::Stop;
    }
    let Some(delta) = advance.next_deadline.checked_sub(raw) else {
        return TimerAction::Invalid;
    };
    let Some(next) = timebase::checked_compare(raw, delta) else {
        return TimerAction::Invalid;
    };
    run.last_compare = next;
    TimerAction::Rearm(next)
}

/// Timer must already be stopped, IRQs masked. Retire this event owner
/// before an independent deadline/watchdog can program the device.
pub(crate) fn finish_periodic() -> Option<PeriodicReport> {
    if local_irq::enabled() {
        return None;
    }
    let run = PERIODIC.lock().take()?;
    if run.delivered != run.limit {
        return None;
    }
    Some(PeriodicReport {
        delivered: run.delivered,
        periods: run.periods,
        coalesced: run.periods.checked_sub(u64::from(run.delivered))?,
        origin: run.origin,
        last_compare: run.last_compare,
    })
}

/// Cancel solely after the caller has stopped hardware delivery and masked
/// interrupts. Partial qualification must never leave a periodic owner live.
pub(crate) fn cancel_periodic() {
    assert!(!local_irq::enabled());
    PERIODIC.lock().take();
}
