//! Pure bounded policy for explicit selected DWM graceful retirement only.
//! No grants, child lookup, descriptors, signals or system ABI here. Existing
//! direct fixture and legacy RETIRE continue through the original policy.
use super::cohort_policy as policy;

pub const GRACEFUL_RETIRE: u16 = 6;
pub const GRACEFUL_READY: u16 = 7;
pub const GRACE_MS: u64 = 15_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Observation {
    Live,
    // The real supervisor constructs this only from actual Child::try_wait.
    Exited { kind: i32, code: i32 },
    WaitError,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision { Wait, ReportClean, Abort(u32) }

pub struct GracefulRetirement {
    ids: policy::Ids,
    web_pid: u32,
    network_pid: u32,
    deadline: u64,
}

pub fn is_graceful_request(packet: &[u8]) -> bool {
    packet.len() == policy::FRAME_LEN
        && u16::from_le_bytes([packet[6], packet[7]]) == GRACEFUL_RETIRE
}

impl GracefulRetirement {
    /// Call from real DWM-owned Running branch only; `owner_live` reflects
    /// authenticated DWM/report/UI-control ownership, `children_live` must
    /// come from real still-owned direct children. No authority in a PID.
    pub fn begin(packet: &[u8], ids: policy::Ids, web_pid: u32, network_pid: u32,
        running_dwm: bool, owner_live: bool, children_live: bool, now: u64) -> Result<Self,u32> {
        let valid_core = |v| v > 0 && v < u64::MAX - 1;
        let valid_pid = |v| v > 1 && v != u32::MAX;
        if !running_dwm || !owner_live || !children_live
            || !valid_core(ids.web) || !valid_core(ids.network) || ids.web == ids.network
            || !valid_pid(web_pid) || !valid_pid(network_pid) || web_pid == network_pid
            || packet != policy::reply(GRACEFUL_RETIRE, Some(ids), 0, 0, 0) {
            return Err(policy::PROTOCOL);
        }
        let deadline = now.checked_add(GRACE_MS).ok_or(policy::TIMEOUT)?;
        Ok(Self { ids, web_pid, network_pid, deadline })
    }

    pub fn ready_packet(&self) -> [u8; policy::FRAME_LEN] {
        policy::reply(GRACEFUL_READY, Some(self.ids), self.web_pid, self.network_pid, 0)
    }

    pub fn retired_packet(&self) -> [u8; policy::FRAME_LEN] {
        policy::reply(policy::RETIRED, Some(self.ids), 0, 0, 0)
    }

    /// The original absolute deadline never resets. Only a genuinely open
    /// authenticated UI/report owner, quiet control, and two actual normal
    /// exit statuses allow a clean receipt. Any extra control packet (even
    /// legacy RETIRE, an explicit abort here), EOF, fault, nonzero or wait
    /// failure is a nonzero cancellation, never a clean retirement. Caller
    /// still must successfully send the exact RETIRED packet before recording
    /// the terminal clean result; EAGAIN may retry within the same deadline.
    pub fn check(&self, now: u64, owner_live: bool, control_quiet: bool,
        web: Observation, network: Observation) -> Decision {
        if now >= self.deadline { return Decision::Abort(policy::TIMEOUT); }
        if !owner_live || !control_quiet { return Decision::Abort(policy::PROTOCOL); }
        let clean = |v| matches!(v, Observation::Exited { kind: 0, code: 0 });
        let failed = |v| !matches!(v, Observation::Live) && !clean(v);
        if failed(web) || failed(network) { return Decision::Abort(policy::MEMBER_EXIT); }
        if clean(web) && clean(network) { Decision::ReportClean } else { Decision::Wait }
    }
}
