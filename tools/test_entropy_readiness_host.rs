//! Normal source/readiness lifecycle of the actual kernel entropy module.
//! Synthetic seeds below are test fixtures only; no entropy-quality claim.
#![allow(dead_code)]
use std::cell::Cell;
mod sync {
    use std::sync::{Mutex, MutexGuard};
    pub struct SpinLock<T>(Mutex<T>);
    impl<T> SpinLock<T> {
        pub const fn new(value: T) -> Self { Self(Mutex::new(value)) }
        pub fn lock(&self) -> MutexGuard<'_, T> { self.0.lock().unwrap() }
        pub fn try_lock(&self) -> Option<MutexGuard<'_, T>> { self.0.try_lock().ok() }
    }
}
mod clock {
    pub fn monotonic_ns() -> u64 { 100 }
    pub fn realtime() -> Option<(u64,u64)> { Some((1798300000, 0)) }
}
mod memory { pub fn serial_write(_: &str) {} }
struct FmtBuf(String);
impl FmtBuf {
    fn new() -> Self { Self(String::new()) }
    fn push_str(&mut self, s: &str) { self.0.push_str(s); }
    fn push_u64(&mut self, x: u64) { self.0.push_str(&x.to_string()); }
    fn as_str(&self) -> &str { &self.0 }
}
thread_local! { static AVAILABLE: Cell<usize> = const { Cell::new(0) }; }
mod drivers {
    pub mod virtio_rng {
        pub fn try_fill_bytes(out: &mut [u8]) -> usize {
            let n = crate::AVAILABLE.with(|a| a.get()).min(out.len());
            out[..n].fill(0x5a);
            n
        }
    }
}
#[path = "../kernel/src/entropy.rs"]
mod entropy;
use entropy::*;

#[test]
fn normal_readiness_lifecycle() {
    let mut out = [0x33; 32];
    assert_eq!(try_fill_bytes(&mut []), Ok(()));
    assert_eq!(try_fill_bytes(&mut out), Err(EntropyUnavailable));
    assert_eq!(out, [0x33; 32]);
    mix_irq_jitter(99);
    mix_untrusted_bytes(b"supplemental userspace data");
    assert_eq!(try_fill_bytes(&mut out), Err(EntropyUnavailable));
    assert_eq!(out, [0x33; 32]);
    let mut stack = [0;16];
    assert_eq!(fill_bootstrap_bytes(&mut stack), BootstrapRandom::CompatibilityOnly);
    assert_eq!(try_fill_bytes(&mut out), Err(EntropyUnavailable));
    assert_eq!(out, [0x33; 32]);
    AVAILABLE.with(|a| a.set(TRUSTED_SEED_BYTES - 1));
    assert_eq!(try_fill_bytes(&mut out), Err(EntropyUnavailable));
    assert_eq!(out, [0x33; 32]);
    AVAILABLE.with(|a| a.set(TRUSTED_SEED_BYTES));
    assert_eq!(try_fill_bytes(&mut out), Ok(()));
    assert_eq!(fill_bootstrap_bytes(&mut stack), BootstrapRandom::Trusted);
    let mut remaining = vec![0; RESEED_BYTES - out.len() - stack.len()];
    assert_eq!(try_fill_bytes(&mut remaining), Ok(()));
    AVAILABLE.with(|a| a.set(0));
    mix_untrusted_bytes(b"supplemental bytes do not replenish the budget");
    let mut next = [0x44; 16];
    assert_eq!(try_fill_bytes(&mut next), Err(EntropyUnavailable));
    assert_eq!(next, [0x44; 16]);
    assert_eq!(fill_bootstrap_bytes(&mut stack), BootstrapRandom::CompatibilityOnly);
    AVAILABLE.with(|a| a.set(TRUSTED_SEED_BYTES - 1));
    assert_eq!(try_fill_bytes(&mut next), Err(EntropyUnavailable));
    assert_eq!(next, [0x44; 16]);
    AVAILABLE.with(|a| a.set(TRUSTED_SEED_BYTES));
    assert_eq!(try_fill_bytes(&mut next), Ok(()));
    AVAILABLE.with(|a| a.set(0));
    accept_virtio_seed(&[0x91; TRUSTED_SEED_BYTES]);
    let mut whole = vec![0;RESEED_BYTES];
    assert_eq!(try_fill_bytes(&mut whole), Ok(()));
    assert_eq!(try_fill_bytes(&mut next), Err(EntropyUnavailable));
}
