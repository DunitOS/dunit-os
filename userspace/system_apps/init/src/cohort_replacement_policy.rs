//! One transition within an existing private DWM cohort. No PID lookup,
//! executable name, descriptor, network authority, or system ABI here.
use super::{cohort_graceful_policy::Observation, cohort_policy as p};

pub const REQUEST: u16 = 8;
pub const STARTED: u16 = 9;
pub const COMMITTED: u16 = 10;
pub const OLD_REAPED: u16 = 11;
pub const COMMIT_READY: u16 = 12;
const LIMIT_MS: u64 = 60_000;

pub fn is_request(b: &[u8]) -> bool {
    b.len() == p::FRAME_LEN && u16::from_le_bytes([b[6], b[7]]) == REQUEST
}

#[derive(Debug)]
pub struct Transition {
    pub ids: p::Ids,
    old_pid: u32,
    net_pid: u32,
    deadline: u64,
    commit_ready: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    Wait,
    CommitReady,
    CleanOldWait,
}

impl Transition {
    pub fn begin(
        b: &[u8],
        current: p::Ids,
        old_pid: u32,
        net_pid: u32,
        now: u64,
    ) -> Result<Self, u32> {
        if !is_request(b) {
            return Err(p::PROTOCOL);
        }
        let new = u64::from_le_bytes(b[8..16].try_into().unwrap());
        let ids = p::Ids {
            web: new,
            network: current.network,
        };
        let core = |x| (1..u64::MAX - 1).contains(&x);
        let pid = |x| (2..u32::MAX).contains(&x);
        if !core(new)
            || !core(current.web)
            || !core(current.network)
            || current.web == current.network
            || new == current.web
            || new == current.network
            || !pid(old_pid)
            || !pid(net_pid)
            || old_pid == net_pid
            || b != p::reply(REQUEST, Some(ids), 0, 0, 0)
        {
            return Err(p::PROTOCOL);
        }
        let deadline = now.checked_add(LIMIT_MS).ok_or(p::TIMEOUT)?;
        Ok(Self {
            ids,
            old_pid,
            net_pid,
            deadline,
            commit_ready: false,
        })
    }

    pub fn started(&self, new_pid: u32) -> Result<[u8; p::FRAME_LEN], u32> {
        if !(2..u32::MAX).contains(&new_pid) || new_pid == self.old_pid || new_pid == self.net_pid {
            return Err(p::SPAWN);
        }
        Ok(p::reply(STARTED, Some(self.ids), new_pid, self.net_pid, 0))
    }

    pub fn check(
        &self,
        now: u64,
        owner_live: bool,
        old: Observation,
        new: Observation,
        net: Observation,
        cmd: Option<&[u8]>,
    ) -> Result<Step, u32> {
        if now >= self.deadline {
            return Err(p::TIMEOUT);
        }
        if !owner_live {
            return Err(p::PROTOCOL);
        }
        if new != Observation::Live || net != Observation::Live {
            return Err(p::MEMBER_EXIT);
        }
        if let Some(b) = cmd {
            if self.commit_ready || b != p::reply(COMMITTED, Some(self.ids), 0, 0, 0) {
                return Err(p::PROTOCOL);
            }
            // Old remains live through COMMIT_READY. Only then can UI submit
            // normal shutdown to the real old Web, on its existing channel.
            if old != Observation::Live {
                return Err(p::MEMBER_EXIT);
            }
            return Ok(Step::CommitReady);
        }
        match old {
            Observation::Live => Ok(Step::Wait),
            Observation::Exited { kind: 0, code: 0 } if self.commit_ready => Ok(Step::CleanOldWait),
            _ => Err(p::MEMBER_EXIT),
        }
    }

    pub fn commit_ready_packet(&self) -> [u8; p::FRAME_LEN] {
        p::reply(COMMIT_READY, Some(self.ids), self.old_pid, self.net_pid, 0)
    }
    pub fn commit_ready_sent(&mut self) {
        self.commit_ready = true;
    }
    pub fn old_reaped_packet(&self) -> [u8; p::FRAME_LEN] {
        p::reply(OLD_REAPED, Some(self.ids), self.old_pid, self.net_pid, 0)
    }
}
