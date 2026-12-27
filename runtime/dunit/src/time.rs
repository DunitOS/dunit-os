//! Monotonic time and blocking sleep through the native wait-set.
use crate::{error::checked, Error, Result};
pub use core::time::Duration;
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Instant(u64);
impl Instant {
    pub fn now() -> Result<Self> {
        let mut time = [0u64; 2];
        checked(libdunit::syscall2(
            libdunit::SYSCALL_CLOCK_GET_TIME,
            1,
            time.as_mut_ptr() as usize,
        ))?;
        let ns = time[0]
            .checked_mul(1_000_000_000)
            .and_then(|sec| sec.checked_add(time[1]))
            .ok_or(Error(libdunit::EINVAL))?;
        Ok(Self(ns))
    }
    pub fn checked_add(self, duration: Duration) -> Option<Self> {
        self.0
            .checked_add(u64::try_from(duration.as_nanos()).ok()?)
            .map(Self)
    }
    pub fn saturating_duration_since(self, earlier: Self) -> Duration {
        Duration::from_nanos(self.0.saturating_sub(earlier.0))
    }
    pub fn elapsed(self) -> Result<Duration> {
        Ok(Duration::from_nanos(Self::now()?.0.saturating_sub(self.0)))
    }
    pub fn deadline(self, token: u64) -> crate::event::Interest {
        crate::event::Interest::timer(self.0, token)
    }
}
/// Elapsed time in Dunit's native kernel monotonic timebase. This is the
/// same boot-relative counter used by SystemStats uptime, not UTC or an
/// estimate from process runtime. Works when CLOCK_MONOTONIC is available
/// even if complete global SystemStats are not.
pub fn kernel_uptime() -> Result<Duration> {
    Ok(Duration::from_nanos(Instant::now()?.0))
}

pub(crate) fn timeout_ns(duration: Duration) -> Result<u64> {
    let ns = u64::try_from(duration.as_nanos()).map_err(|_| Error(libdunit::EINVAL))?;
    if ns == libdunit::wait_set::INFINITE {
        Err(Error(libdunit::EINVAL))
    } else {
        Ok(ns)
    }
}
pub fn sleep(duration: Duration) -> Result<()> {
    libdunit::wait_set::wait(&[], &mut [], timeout_ns(duration)?)
        .map(|_| ())
        .map_err(Error)
}

/// Bootloader UTC seconds plus monotonic uptime; returns EOPNOTSUPP when boot UTC is unavailable.
pub fn realtime_secs() -> Result<u64> {
    let mut time = [0u64; 2];
    checked(libdunit::syscall2(
        libdunit::SYSCALL_CLOCK_GET_TIME,
        0,
        time.as_mut_ptr() as usize,
    ))?;
    Ok(time[0])
}
