//! Reusable synchronous native syscall services. Service code neither infers
//! Process identity nor dereferences a raw user pointer. The dispatch caller
//! supplies an authenticated address-space owner's numeric range validation
//! and checked mapped copy. In particular no file/seat/handle/wait policy is
//! recreated here.
use crate::native_call::numbers::{EINVAL, EOPNOTSUPP};

const TIMESPEC_BYTES: usize = 2 * core::mem::size_of::<u64>();

/// Native ClockGetTime (`CLOCK_REALTIME = 0`, `CLOCK_MONOTONIC = 1`).
/// Output is the existing two little-endian u64 words, seconds and nanos.
/// Preserve the production x86 error order: reject selector, validate
/// numeric output span, sample common clock, report absent UTC, then perform
/// the mapped copy (with full-page permissions and ownership checked by the
/// caller). Never pretend unavailable RTC data is a monotonic wall clock.
pub(crate) fn clock_gettime(
    clock_id: u64,
    out: u64,
    validate_range: impl FnOnce(u64, usize) -> Result<(), i64>,
    copy_to_user: impl FnOnce(u64, &[u8]) -> Result<(), i64>,
) -> i64 {
    if clock_id > 1 {
        return EINVAL;
    }
    if let Err(error) = validate_range(out, TIMESPEC_BYTES) {
        return error;
    }
    let ns = crate::clock::monotonic_ns();
    let (sec, nsec) = if clock_id == 0 {
        match crate::clock::realtime() {
            Some(value) => value,
            None => return EOPNOTSUPP,
        }
    } else {
        (ns / 1_000_000_000, ns % 1_000_000_000)
    };
    let mut bytes = [0; TIMESPEC_BYTES];
    bytes[..8].copy_from_slice(&sec.to_le_bytes());
    bytes[8..].copy_from_slice(&nsec.to_le_bytes());
    copy_to_user(out, &bytes)
        .map(|_| 0)
        .unwrap_or_else(|error| error)
}
