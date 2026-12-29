use crate::sys::pal::dunit_time::{self, Stamp};
use crate::time::{Duration, Instant};
use crate::{fmt, io};
use core::num::niche_types::Nanoseconds;

pub const UNIX_EPOCH: SystemTime = SystemTime(Stamp::EPOCH);
#[derive(Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SystemTime(Stamp);
impl SystemTime {
    pub const MIN: Self = Self(Stamp::MIN);
    pub const MAX: Self = Self(Stamp::MAX);
    #[allow(dead_code)]
    pub fn new(sec: i64, nsec: i64) -> Result<Self, io::Error> {
        Stamp::new(sec, nsec).map(Self).ok_or_else(|| io::Error::from_raw_os_error(dunit_time::EINVAL))
    }
    pub fn now() -> Self {
        Self(clock_or_panic(dunit_time::CLOCK_REALTIME))
    }
    pub fn sub_time(&self, other: &Self) -> Result<Duration, Duration> { self.0.duration_since(other.0) }
    pub fn checked_add_duration(&self, other: &Duration) -> Option<Self> { self.0.checked_add(*other).map(Self) }
    pub fn checked_sub_duration(&self, other: &Duration) -> Option<Self> { self.0.checked_sub(*other).map(Self) }
}
impl fmt::Debug for SystemTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SystemTime").field("tv_sec", &self.0.seconds()).field("tv_nsec", &self.0.nanos()).finish()
    }
}
fn clock_or_panic(id: i32) -> Stamp {
    dunit_time::try_clock(id).unwrap_or_else(|e| panic!("native Dunit clock {id} failed: {}", io::Error::from_raw_os_error(e)))
}
pub fn now() -> Instant {
    let t = clock_or_panic(dunit_time::CLOCK_MONOTONIC);
    // SAFETY: Stamp's constructor enforces 0..1_000_000_000.
    let nanos = unsafe { Nanoseconds::new_unchecked(t.nanos()) };
    Instant { secs: t.seconds(), nanos }
}
