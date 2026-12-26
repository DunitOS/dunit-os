//! Monotonic clock and deadline interface. On x86 HPET is preferred over
//! compatibility PIT time; timer events remain PIT/APIC. On ARM the generic
//! virtual counter is independent of routed timer delivery. The deadline
//! arithmetic is shared; no timer interrupt implies scheduler admission.
#[cfg(target_arch = "aarch64")]
#[path = "clock/arm.rs"]
pub(crate) mod arm;
#[cfg(target_arch = "aarch64")]
#[path = "clock/arm_wait.rs"]
pub(crate) mod arm_wait;
#[cfg(target_arch = "x86_64")]
#[path = "clock/hpet.rs"]
mod hpet;
#[path = "clock/timebase.rs"]
pub(crate) mod timebase;
#[path = "clock/wait_registry.rs"]
pub(crate) mod wait_registry;
#[cfg(target_arch = "x86_64")]
use core::sync::atomic::{AtomicI64, AtomicU64, Ordering};
#[cfg(all(target_arch = "x86_64", feature = "boot-smoke-tests"))]
pub(crate) use hpet::probe_ticks_to_ns;

pub const TICKS_PER_SECOND: u64 = timebase::TICKS_PER_SECOND;
#[cfg(target_arch = "x86_64")]
const PIT_DIVISOR: u16 = 11_931;
#[cfg(target_arch = "x86_64")]
static BOOT_EPOCH_SECONDS: AtomicI64 = AtomicI64::new(-1);
#[cfg(target_arch = "x86_64")]
static MONOTONIC_TICKS: AtomicU64 = AtomicU64::new(0);

#[cfg(target_arch = "x86_64")]
pub fn init_pit() {
    BOOT_EPOCH_SECONDS.store(
        unsafe { crate::hal::hal_boot_epoch_seconds() },
        Ordering::Relaxed,
    );
    let base_ns = MONOTONIC_TICKS
        .load(Ordering::Relaxed)
        .saturating_mul(1_000_000_000 / TICKS_PER_SECOND);
    let high_resolution = hpet::init(base_ns);
    let mut line = crate::FmtBuf::new();
    line.push_str(if high_resolution {
        "[CLOCK] source=hpet resolution_ns="
    } else {
        "[CLOCK] source=pit resolution_ns="
    });
    line.push_u64(hpet::resolution_ns().unwrap_or(1_000_000_000 / TICKS_PER_SECOND));
    line.push_str(" event=pit-100hz\r\n");
    crate::memory::serial_write(line.as_str());
    unsafe {
        crate::hal::hal_outb(0x43, 0x36);
        crate::hal::hal_outb(0x40, PIT_DIVISOR as u8);
        crate::hal::hal_outb(0x40, (PIT_DIVISOR >> 8) as u8);
    }
}

/// Record an effective BSP event from the PIT or its local APIC watchdog.
#[inline]
#[cfg(target_arch = "x86_64")]
pub fn on_tick() {
    let ticks = MONOTONIC_TICKS.fetch_add(1, Ordering::Relaxed);
    crate::entropy::mix_irq_jitter(ticks);
}

#[inline]
/// Actual PIT interrupt deliveries, independent of the HPET clock source.
#[cfg(all(target_arch = "x86_64", feature = "boot-smoke-tests"))]
pub(crate) fn pit_interrupts() -> u64 {
    crate::interrupts::pit_irq_count()
}

pub fn monotonic_ticks() -> u64 {
    monotonic_ns() / (1_000_000_000 / TICKS_PER_SECOND)
}

pub fn monotonic_ns() -> u64 {
    #[cfg(target_arch = "x86_64")]
    {
        hpet::now().unwrap_or_else(|| {
            MONOTONIC_TICKS
                .load(Ordering::Relaxed)
                .saturating_mul(timebase::COMPAT_TICK_NS)
        })
    }
    #[cfg(target_arch = "aarch64")]
    {
        arm::now().expect("ARM clocksource not initialized")
    }
}

#[derive(Clone, Copy)]
pub struct Deadline(timebase::DeadlinePoint);
impl Deadline {
    #[cfg(target_arch = "aarch64")]
    pub(crate) fn at(absolute_ns: u64) -> Self {
        Self(timebase::DeadlinePoint::at(absolute_ns))
    }
    pub fn after_ms(ms: u64) -> Self {
        Self(timebase::DeadlinePoint::after_ms(monotonic_ns(), ms))
    }
    #[inline]
    pub fn expired(self) -> bool {
        self.0.expired_at(monotonic_ns())
    }
    pub fn at_ns(self) -> u64 {
        self.0.at_ns()
    }
    #[cfg(target_arch = "aarch64")]
    pub(crate) fn remaining_ns(self) -> u64 {
        self.0.remaining(monotonic_ns())
    }
}

/// Bootloader UTC epoch plus monotonic timebase; absence is explicit.
pub fn realtime() -> Option<(u64, u64)> {
    #[cfg(target_arch = "x86_64")]
    {
        let epoch = BOOT_EPOCH_SECONDS.load(Ordering::Relaxed);
        if epoch < 0 {
            return None;
        }
        timebase::realtime(epoch, monotonic_ns())
    }
    #[cfg(target_arch = "aarch64")]
    {
        None
    } // wall-clock handoff is not yet qualified on ARM.
}
pub fn is_high_resolution() -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        hpet::resolution_ns().is_some()
    }
    #[cfg(target_arch = "aarch64")]
    {
        arm::resolution_ns().is_some()
    }
}
#[no_mangle]
pub extern "C" fn kernel_clock_ns() -> u64 {
    monotonic_ns()
}

#[cfg(all(target_arch = "x86_64", feature = "boot-smoke-tests"))]
pub fn run_clock_probe() {
    if !is_high_resolution() {
        crate::memory::serial_write("[CLOCK-PROBE] PIT fallback active\r\n");
        return;
    }
    let irq = crate::sync::InterruptGuard::new();
    let ticks = MONOTONIC_TICKS.load(Ordering::Relaxed);
    let start = monotonic_ns();
    let mut end = start;
    for _ in 0..10_000_000 {
        end = monotonic_ns();
        assert!(end >= start, "clock regressed");
        if end - start >= 2_000_000 {
            break;
        }
        core::hint::spin_loop();
    }
    assert!(
        end - start >= 2_000_000,
        "clock did not progress with IRQ disabled"
    );
    assert_eq!(MONOTONIC_TICKS.load(Ordering::Relaxed), ticks);
    drop(irq);
    crate::memory::serial_write(
        "[CLOCK-PROBE] IRQ-off counter progress >=2000000 ns, PIT delivery unchanged OK\r\n",
    );
}
