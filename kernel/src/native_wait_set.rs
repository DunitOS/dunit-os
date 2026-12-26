//! Shared existing call-scoped native WaitSet request/owned snapshot and
//! level-ready event planning. Object authority and blocking/restart belong
//! to the actual caller; this code never resolves a numeric global fd/PID.
use crate::native_call::numbers::{EINVAL, ENOMEM};
use alloc::vec::Vec;
use dunit_wait_abi::{Event, Interest, ELAPSED, INFINITE, MAX_INTERESTS, TIMER};

pub(crate) struct Request {
    count: usize,
    capacity: usize,
}
impl Request {
    pub(crate) fn validate(count: usize, capacity: usize, flags: u64) -> Result<Self, i64> {
        if flags != 0 || count > MAX_INTERESTS || capacity < count || capacity > MAX_INTERESTS {
            return Err(EINVAL);
        }
        Ok(Self { count, capacity })
    }
    pub(crate) fn input_len(&self) -> usize { self.count * 32 }
    pub(crate) fn output_len(&self) -> usize { self.count * 24 }

    /// The architecture/owner copies and preflights the entire wire request
    /// before binding objects. Preserve array ordering and exact bindings.
    pub(crate) fn snapshot(
        self,
        bytes: &[u8],
        mut bind: impl FnMut(&Interest) -> Result<u64, i64>,
    ) -> Result<Snapshot, i64> {
        if bytes.len() != self.input_len() { return Err(EINVAL); }
        let mut interests = Vec::new();
        interests.try_reserve_exact(self.count).map_err(|_| ENOMEM)?;
        for bytes in bytes.chunks_exact(32) {
            let interest = Interest::decode(bytes.try_into().unwrap());
            if !interest.valid() { return Err(EINVAL); }
            let identity = bind(&interest)?;
            interests.push((interest, identity));
        }
        Ok(Snapshot { interests, capacity: self.capacity })
    }
}

pub(crate) struct Snapshot {
    interests: Vec<(Interest, u64)>,
    capacity: usize,
}
impl Snapshot {
    pub(crate) fn output_len(&self) -> usize { self.interests.len() * 24 }

    /// Timer due and overall timeout semantics are identical to the existing
    /// x86 service. Other readiness bits/data come only from the caller's
    /// authenticated object owner. No queue registration or source mutation.
    pub(crate) fn evaluate(
        &self,
        now: u64,
        deadline: u64,
        mut probe: impl FnMut(&Interest, u64) -> (u32, u64),
    ) -> Result<Evaluation, i64> {
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(self.capacity * 24).map_err(|_| ENOMEM)?;
        let mut wake_deadline = deadline;
        for (interest, identity) in &self.interests {
            let (events, data) = if interest.kind == TIMER {
                wake_deadline = wake_deadline.min(interest.deadline_ns);
                (if now >= interest.deadline_ns { ELAPSED } else { 0 }, 0)
            } else {
                probe(interest, *identity)
            };
            if events != 0 {
                bytes.extend_from_slice(&Event { token: interest.token, events, reserved: 0, data }.encode());
            }
        }
        if !bytes.is_empty() || now >= deadline {
            Ok(Evaluation::Ready(bytes))
        } else {
            Ok(Evaluation::Wait(wake_deadline))
        }
    }
}

pub(crate) enum Evaluation {
    Ready(Vec<u8>),
    Wait(u64),
}

/// The ABI timeout is relative nanoseconds; MAX is the infinite sentinel,
/// whereas finite overflowing timeouts saturate below that sentinel.
pub(crate) fn deadline(now: u64, timeout: u64) -> u64 {
    if timeout == INFINITE { INFINITE } else { now.saturating_add(timeout).min(INFINITE - 1) }
}
