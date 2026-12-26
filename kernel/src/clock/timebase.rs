//! Architecture-independent checked clock conversion, deadline and phase
//! arithmetic. Hardware programming and scheduler wake policy are separate.
pub(crate) const NS_PER_SECOND: u64 = 1_000_000_000;
pub(crate) const NS_PER_MS: u64 = 1_000_000;
pub(crate) const TICKS_PER_SECOND: u64 = 100;
pub(crate) const COMPAT_TICK_NS: u64 = NS_PER_SECOND / TICKS_PER_SECOND;

/// Wide intermediate preserves x86 HPET saturation and ARM scale accuracy.
pub(crate) fn scale_floor(value: u64, numerator: u64, denominator: u64) -> Option<u64> {
    if denominator == 0 {
        return None;
    }
    Some(
        (u128::from(value) * u128::from(numerator) / u128::from(denominator))
            .min(u128::from(u64::MAX)) as u64,
    )
}

#[cfg(any(target_arch = "aarch64", test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Hertz(u64);
#[cfg(any(target_arch = "aarch64", test))]
impl Hertz {
    pub(crate) fn new(hz: u64) -> Option<Self> {
        (hz != 0).then_some(Self(hz))
    }
    pub(crate) fn get(self) -> u64 {
        self.0
    }
    pub(crate) fn resolution_ns(self) -> u64 {
        NS_PER_SECOND.div_ceil(self.0)
    }
    pub(crate) fn ticks_to_ns(self, ticks: u64) -> u64 {
        scale_floor(ticks, NS_PER_SECOND, self.0).expect("nonzero Hertz")
    }
    /// Deadline conversion rounds UP, so fractional source ticks cannot
    /// cause early expiration. Overflow fails explicitly.
    pub(crate) fn ns_to_ticks_ceil(self, ns: u64) -> Option<u64> {
        u64::try_from((u128::from(ns) * u128::from(self.0)).div_ceil(u128::from(NS_PER_SECOND)))
            .ok()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DeadlinePoint(u64);
impl DeadlinePoint {
    #[cfg(target_arch = "aarch64")]
    pub(crate) fn at(absolute_ns: u64) -> Self {
        Self(absolute_ns)
    }
    /// Preserve existing Dunit semantics: zero milliseconds means one
    /// compatibility scheduling tick, not an already-expired deadline.
    pub(crate) fn after_ms(now: u64, ms: u64) -> Self {
        let duration = if ms == 0 {
            COMPAT_TICK_NS
        } else {
            ms.saturating_mul(NS_PER_MS)
        };
        Self(now.saturating_add(duration))
    }
    pub(crate) fn at_ns(self) -> u64 {
        self.0
    }
    pub(crate) fn expired_at(self, now: u64) -> bool {
        now >= self.0
    }
    #[cfg(any(target_arch = "aarch64", test))]
    pub(crate) fn remaining(self, now: u64) -> u64 {
        self.0.saturating_sub(now)
    }
}

#[cfg(any(target_arch = "x86_64", test))]
pub(crate) fn realtime(epoch: i64, ns: u64) -> Option<(u64, u64)> {
    if epoch < 0 {
        return None;
    }
    Some((
        (epoch as u64).checked_add(ns / NS_PER_SECOND)?,
        ns % NS_PER_SECOND,
    ))
}

/// Extend the minimum architected ARM counter width (56 bits) by accepting
/// forward samples within half a wrap. A stale/backward sample is ignored,
/// including a sample read before another CPU published a newer total.
/// Qualification assumes at least one observation per half-wrap interval;
/// suspend/firmware time discontinuity needs a separate clocksource policy.
#[cfg(any(target_arch = "aarch64", test))]
pub(crate) fn extend_counter56(origin: u64, previous: u64, sample: u64) -> u64 {
    const MASK: u64 = (1 << 56) - 1;
    let prev_low = origin.wrapping_add(previous) & MASK;
    let delta = sample.wrapping_sub(prev_low) & MASK;
    if delta >= 1 << 55 {
        previous
    } else {
        previous.saturating_add(delta)
    }
}

/// Periodic deadline schedule anchored to the initial source count. Compute
/// each compare from the phase, not interrupt-arrival + interval; a late IRQ
/// reports missed periods explicitly instead of inventing deliveries.
#[cfg(any(target_arch = "aarch64", test))]
#[derive(Clone, Copy, Debug)]
pub(crate) struct PeriodicSchedule {
    origin: u64,
    source: Hertz,
    events: Hertz,
    next: u64,
}
#[cfg(any(target_arch = "aarch64", test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PeriodAdvance {
    pub(crate) periods: u64,
    pub(crate) next_deadline: u64,
}
#[cfg(any(target_arch = "aarch64", test))]
impl PeriodicSchedule {
    pub(crate) fn new(origin: u64, source: Hertz, events: Hertz) -> Option<Self> {
        if events.get() > source.get() {
            return None;
        }
        let schedule = Self {
            origin,
            source,
            events,
            next: 1,
        };
        schedule.next_deadline()?;
        Some(schedule)
    }
    fn at(&self, index: u64) -> Option<u64> {
        let ticks = u64::try_from(
            (u128::from(index) * u128::from(self.source.get()))
                .div_ceil(u128::from(self.events.get())),
        )
        .ok()?;
        self.origin.checked_add(ticks)
    }
    pub(crate) fn next_deadline(&self) -> Option<u64> {
        self.at(self.next)
    }
    pub(crate) fn observe(&mut self, now: u64) -> Option<PeriodAdvance> {
        if now < self.next_deadline()? {
            return None;
        }
        let elapsed = now.checked_sub(self.origin)?;
        let due = u64::try_from(
            u128::from(elapsed) * u128::from(self.events.get()) / u128::from(self.source.get()),
        )
        .ok()?;
        let periods = due.checked_sub(self.next)?.checked_add(1)?;
        let next = due.checked_add(1)?;
        let deadline = self.at(next)?;
        if deadline <= now {
            return None;
        }
        self.next = next;
        Some(PeriodAdvance {
            periods,
            next_deadline: deadline,
        })
    }
}

/// A compare based on the raw architected counter must not cross its minimum
/// 56-bit rollover until an explicit wrap-aware clockevent implementation.
#[cfg(any(target_arch = "aarch64", test))]
pub(crate) fn checked_compare(start: u64, delta: u64) -> Option<u64> {
    const MASK: u64 = (1 << 56) - 1;
    if delta == 0 || (start & MASK).checked_add(delta)? > MASK {
        return None;
    }
    start.checked_add(delta)
}
