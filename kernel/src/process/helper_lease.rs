//! Single-attempt, supervisor-issued outbound helper authorization.
//! No generic handle transfer/inheritance and no environment grant IDs.
use super::*;
use crate::syscall::{EBUSY, EINVAL, ENOENT, EPERM};

pub(super) const MAX_TTL_MS: u64 = 30_000;
pub(crate) const MAX_IMAGE: usize = 8 * 1024 * 1024;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Lease {
    Empty,
    Available { digest: [u8; 32], deadline: u64 },
    Reserved { deadline: u64 },
    Cancelled,
}
impl Lease {
    pub(super) const fn new() -> Self { Self::Empty }
    pub(super) fn issue(&mut self, digest: [u8; 32], now: u64, ttl_ms: u64) -> Result<(), i64> {
        if ttl_ms == 0 || ttl_ms > MAX_TTL_MS || digest == [0; 32] { return Err(EINVAL); }
        if matches!(*self, Self::Available { deadline, .. } if now >= deadline) { *self = Self::Empty; }
        if *self != Self::Empty { return Err(EBUSY); }
        let deadline = now.checked_add(ttl_ms * 1_000_000).ok_or(EINVAL)?;
        *self = Self::Available { digest, deadline };
        Ok(())
    }
    pub(super) fn cancel(&mut self) {
        *self = match *self { Self::Reserved { .. } | Self::Cancelled => Self::Cancelled, _ => Self::Empty };
    }
    pub(super) fn reserve(&mut self, now: u64) -> Result<[u8;32], i64> {
        match *self {
            Self::Available { digest, deadline } if now < deadline => {
                *self = Self::Reserved { deadline };
                Ok(digest)
            }
            Self::Available { .. } => { *self = Self::Empty; Err(EPERM) }
            Self::Empty => Err(EPERM),
            _ => Err(EBUSY),
        }
    }
    /// A rejected explicit attempt is spent, not silently retried. The trusted
    /// supervisor may issue a fresh authorization after the failure is visible.
    pub(super) fn finish(&mut self, now: u64) -> Result<(), i64> {
        let accepted = matches!(*self, Self::Reserved { deadline } if now < deadline);
        if matches!(*self, Self::Reserved { .. } | Self::Cancelled) { *self = Self::Empty; }
        if accepted { Ok(()) } else { Err(EPERM) }
    }
    pub(super) fn abandon(&mut self) {
        if matches!(*self, Self::Reserved { .. } | Self::Cancelled) { *self = Self::Empty; }
    }
    pub(super) fn blocks_exec(&self, now: u64) -> bool {
        match *self { Self::Empty => false, Self::Available { deadline, .. } => now < deadline, _ => true }
    }
}

/// Bind the short-lived permission to the actual live, ordinary direct child
/// of the NET_ROOT supervisor. The receiving parent obtains no socket grant.
pub(crate) fn change(root: Handle, child: ProcessId, digest: Option<[u8;32]>, ttl_ms: u64) -> Result<(), i64> {
    let supervisor = super::packet::supervisor(root)?;
    let now = crate::clock::monotonic_ns();
    with_task_record(child, |process, record| {
        if record.parent != Some(supervisor) || process.is_kernel || process.privileged || record.owner.is_some() {
            return Ok(Err(EPERM));
        }
        if matches!(record.state, ProcessState::Dead | ProcessState::Reaped) { return Ok(Err(ENOENT)); }
        Ok(match digest {
            Some(identity) => process.net_helper_lease.issue(identity, now, ttl_ms),
            None => { process.net_helper_lease.cancel(); Ok(()) }
        })
    }).map_err(|_| ENOENT)?
}

pub(crate) fn reserve() -> Result<[u8;32], i64> {
    with_current_process_mut(|parent| parent.net_helper_lease.reserve(crate::clock::monotonic_ns())).ok_or(EPERM)?
}
pub(crate) fn abandon() {
    let _ = with_current_process_mut(|parent| parent.net_helper_lease.abandon());
}
/// Irrevocable authorization point before the prepared child becomes runnable.
/// If publication or grant installation fails, ordinary autoreap owns cleanup.
pub(crate) fn install(pid: ProcessId) -> Result<(), i64> {
    with_current_process_mut(|parent| parent.net_helper_lease.finish(crate::clock::monotonic_ns())).ok_or(EPERM)??;
    let caller = current_pid().ok_or(EPERM)?;
    with_task_record(pid, |process, record| {
        if record.parent != Some(caller) || record.state != ProcessState::Prepared || process.is_kernel || process.privileged || process.net_helper_claim.is_some() {
            return Ok(Err(EPERM));
        }
        // SCOPE_TCP authorizes outbound TCP and DNS through the existing socket
        // adapter, but not arbitrary UDP, listeners, privileged ports or raw NICs.
        let grant = process.handle_table.insert(HandleObject::NetConnect { scope: dunit_socket_abi::SCOPE_TCP }, crate::handle::RIGHT_NET_CONNECT);
        process.net_helper_claim = Some(grant);
        Ok(Ok(()))
    }).map_err(|_| ENOENT)?
}
pub(crate) fn claim() -> Result<Handle,i64> {
    with_current_process_mut(|child| {
        let handle = child.net_helper_claim.take().ok_or(EPERM)?;
        if child.net_connect(handle).ok() != Some(dunit_socket_abi::SCOPE_TCP) { return Err(EPERM); }
        Ok(handle)
    }).ok_or(EPERM)?
}
