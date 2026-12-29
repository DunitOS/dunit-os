//! Dunit native musl time ABI. No host clock, synthesized wall clock, or Linux syscall alias.
use core::time::Duration;
use super::dunit_abi::{errno, EIO, EINTR};
const NS: i128 = 1_000_000_000;
pub const CLOCK_REALTIME: i32 = 0;
pub const CLOCK_MONOTONIC: i32 = 1;
pub const EINVAL: i32 = 22;
#[repr(C)]
#[derive(Copy, Clone)]
struct Timespec { sec: i64, nsec: i64 }
unsafe extern "C" {
    fn clock_gettime(id: i32, out: *mut Timespec) -> i32;
    fn nanosleep(request: *const Timespec, remaining: *mut Timespec) -> i32;
}
/// Canonical nanoseconds, signed seconds permit dates before UNIX_EPOCH.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct Stamp { sec: i64, nsec: u32 }
impl Stamp {
    pub const MIN: Self = Self { sec: i64::MIN, nsec: 0 };
    pub const MAX: Self = Self { sec: i64::MAX, nsec: 999_999_999 };
    pub const EPOCH: Self = Self { sec: 0, nsec: 0 };
    pub const fn new(sec: i64, nsec: i64) -> Option<Self> {
        if nsec < 0 || nsec >= NS as i64 { None } else { Some(Self { sec, nsec: nsec as u32 }) }
    }
    pub const fn seconds(self) -> i64 { self.sec }
    pub const fn nanos(self) -> u32 { self.nsec }
    fn total(self) -> i128 { i128::from(self.sec) * NS + i128::from(self.nsec) }
    fn from_total(total: i128) -> Option<Self> {
        let sec = i64::try_from(total.div_euclid(NS)).ok()?;
        Self::new(sec, total.rem_euclid(NS) as i64)
    }
    fn as_duration(unsigned_ns: i128) -> Duration {
        // Difference of any two valid stamps <= (u64::MAX secs, 999999999 ns).
        Duration::new((unsigned_ns / NS) as u64, (unsigned_ns % NS) as u32)
    }
    pub fn duration_since(self, earlier: Self) -> Result<Duration, Duration> {
        let diff = self.total() - earlier.total();
        if diff >= 0 { Ok(Self::as_duration(diff)) } else { Err(Self::as_duration(-diff)) }
    }
    pub fn checked_add(self, duration: Duration) -> Option<Self> {
        Self::from_total(self.total() + (duration.as_nanos() as i128))
    }
    pub fn checked_sub(self, duration: Duration) -> Option<Self> {
        Self::from_total(self.total() - (duration.as_nanos() as i128))
    }
}
fn failure() -> i32 { let e = errno(); if e == 0 { EIO } else { e } }
pub fn try_clock(id: i32) -> Result<Stamp, i32> {
    let mut ts = Timespec { sec: 0, nsec: -1 };
    if unsafe { clock_gettime(id, &mut ts) } != 0 { return Err(failure()); }
    let result = Stamp::new(ts.sec, ts.nsec).ok_or(EIO)?;
    if id == CLOCK_MONOTONIC && result.seconds() < 0 { return Err(EIO); }
    Ok(result)
}
/// Relative native sleep; preserve errno failures and never claim completed
/// sleep without a real request. Bounded chunks avoid integer overflow in the
/// current musl millisecond conversion/optional remainder calculation.
pub fn sleep_for(mut duration: Duration) -> Result<(), i32> {
    const CHUNK: Duration = Duration::from_secs(86_400);
    while !duration.is_zero() {
        let part = duration.min(CHUNK);
        let mut req = Timespec { sec: part.as_secs() as i64, nsec: i64::from(part.subsec_nanos()) };
        loop {
            let mut rem = Timespec { sec: -1, nsec: -1 };
            if unsafe { nanosleep(&req, &mut rem) } == 0 { break; }
            let e = failure();
            if e != EINTR { return Err(e); }
            let valid = rem.sec >= 0 && rem.nsec >= 0 && rem.nsec < NS as i64 &&
                (rem.sec < req.sec || (rem.sec == req.sec && rem.nsec <= req.nsec));
            if !valid { return Err(EIO); }
            req = rem;
            if req.sec == 0 && req.nsec == 0 { break; }
        }
        duration -= part;
    }
    Ok(())
}
