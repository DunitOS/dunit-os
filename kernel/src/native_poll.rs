//! Existing native Poll array validation and readiness result planning.
//! Each descriptor is interpreted by the actual owner callback; this
//! module never resolves a numeric global fd or registers a scheduler wait.
use crate::native_call::numbers::EINVAL;
use alloc::vec::Vec;

pub(crate) const POLL_READ: u16 = 1;
pub(crate) const POLL_WRITE: u16 = 2;
pub(crate) const POLL_HUP: u16 = 4;
pub(crate) const POLL_ERROR: u16 = 8;
pub(crate) const POLL_INVALID: u16 = 16;
const MAX_RECORDS: usize = 1024;
const RECORD_SIZE: usize = 8;

pub(crate) struct Request { count: usize }
impl Request {
    pub(crate) fn validate(count: usize) -> Result<Self, i64> {
        if count > MAX_RECORDS { Err(EINVAL) } else { Ok(Self { count }) }
    }
    pub(crate) fn length(&self) -> usize { self.count * RECORD_SIZE }
}

/// Kernel-owned exact little-endian `{fd:i32, requested:u16, returned:u16}`
/// array. Preserve fd/requested bytes and evaluate only after validating
/// *every* requested mask, including ignored negative descriptor rows.
pub(crate) struct Rows { data: Vec<u8> }
impl Rows {
    pub(crate) fn validate(request: Request, data: Vec<u8>) -> Result<Self, i64> {
        if data.len() != request.length() { return Err(EINVAL); }
        if data.chunks_exact(RECORD_SIZE).any(|record| {
            let events = u16::from_le_bytes(record[4..6].try_into().unwrap());
            events & !(POLL_READ | POLL_WRITE) != 0
        }) { return Err(EINVAL); }
        Ok(Self { data })
    }
    #[cfg(any(target_arch = "aarch64", test))]
    pub(crate) fn len(&self) -> usize { self.data.len() / RECORD_SIZE }
    pub(crate) fn bytes(&self) -> &[u8] { &self.data }
    #[cfg(any(target_arch = "aarch64", test))]
    pub(crate) fn descriptors(&self) -> impl Iterator<Item = i32> + '_ {
        self.data.chunks_exact(RECORD_SIZE).map(|record| {
            i32::from_le_bytes(record[..4].try_into().unwrap())
        })
    }
    /// Overwrite all returned fields, count ready *rows* (not event bits).
    /// Negative fds are ignored and never reach the authority callback.
    /// The callback decides nonnegative local/missing descriptor readiness.
    pub(crate) fn evaluate(&mut self, mut probe: impl FnMut(usize, u32, u16) -> u16) -> usize {
        let mut ready = 0;
        for (index, record) in self.data.chunks_exact_mut(RECORD_SIZE).enumerate() {
            let fd = i32::from_le_bytes(record[..4].try_into().unwrap());
            let events = u16::from_le_bytes(record[4..6].try_into().unwrap());
            let returned = if fd < 0 { 0 } else { probe(index, fd as u32, events) };
            record[6..8].copy_from_slice(&returned.to_le_bytes());
            if returned != 0 { ready += 1; }
        }
        ready
    }
}

/// Poll's existing deadline is absolute MONOTONIC ns, unlike call-scoped
/// WaitSet's relative timeout. 0 snapshots; MAX represents infinity.
/// Preserve short circuit so a ready/snapshot request need not sample time.
pub(crate) fn complete(ready: usize, deadline_ns: u64, now: impl FnOnce() -> u64) -> bool {
    ready != 0 || deadline_ns == 0 || now() >= deadline_ns
}
