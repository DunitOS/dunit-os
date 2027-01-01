//! Default-off one-transition implementation of the existing private DWM role
//! lifecycle. All authority remains with the same supervisor and actual Child.
use super::*;
use crate::cohort_replacement_policy::{Step, Transition};

pub(super) struct Replacement {
    ui: Endpoint,
    network: Endpoint,
    web_ui: Endpoint,
    web_net: Endpoint,
    pending: Option<OwnedChild>,
    transition: Option<Transition>,
    consumed: bool,
    // Number of old children actually reaped on a *successful* transition.
    promoted: bool,
}

impl Replacement {
    pub(super) fn prepare() -> Result<Self> {
        let [ui, web_ui] = pair()?;
        let [network, web_net] = pair()?;
        Ok(Self {
            ui,
            network,
            web_ui,
            web_net,
            pending: None,
            transition: None,
            consumed: false,
            promoted: false,
        })
    }
    pub(super) fn ui(&self) -> Result<u32> {
        self.ui.fd()
    }
    pub(super) fn network(&self) -> Result<u32> {
        self.network.fd()
    }
    pub(super) fn close_ui(&mut self) -> Result<()> {
        self.ui.close()
    }
    pub(super) fn close_network(&mut self) -> Result<()> {
        self.network.close()
    }
    pub(super) fn in_transition(&self) -> bool {
        self.transition.is_some()
    }
    pub(super) fn retire(&mut self) -> bool {
        self.transition = None;
        let mut done = true;
        for ep in [
            &mut self.ui,
            &mut self.network,
            &mut self.web_ui,
            &mut self.web_net,
        ] {
            cleanup_endpoint(ep);
            done &= ep.0.is_none();
        }
        if let Some(c) = self.pending.as_mut() {
            done &= c.retire().unwrap_or(false);
        }
        done
    }
    pub(super) fn extra_reaped(&self) -> u32 {
        u32::from(self.promoted || self.pending.as_ref().is_some_and(|c| c.reaped))
    }
}

fn obs(c: &mut Option<OwnedChild>) -> graceful::Observation {
    c.as_mut().map_or(
        graceful::Observation::WaitError,
        OwnedChild::graceful_observation,
    )
}
impl Supervisor {
    /// `rules` checks status metadata; admission additionally requires the
    /// authentic live DWM lease, real current children, and a fresh reserve.
    pub(super) fn begin_replacement(
        &mut self,
        b: &[u8],
        now: u64,
    ) -> core::result::Result<(), u32> {
        if self.policy.phase != policy::Phase::Running
            || self.graceful.is_some()
            || !self.graceful_owner_live()
            || self.replacement.as_ref().is_none_or(|r| r.consumed)
            || self.web.as_ref().map(OwnedChild::id) != Some(self.policy.web_pid)
            || self.network.as_ref().map(OwnedChild::id) != Some(self.policy.network_pid)
            || obs(&mut self.web) != graceful::Observation::Live
            || obs(&mut self.network) != graceful::Observation::Live
        {
            return Err(policy::PROTOCOL);
        }
        #[cfg(feature="private-wing-scoped-pair-audio")]
        if self.audio.as_mut().map(AudioOwner::graceful_observation)!=Some(graceful::Observation::Live){
            return Err(policy::MEMBER_EXIT);
        }
        let state = Transition::begin(
            b,
            self.policy.ids.ok_or(policy::PROTOCOL)?,
            self.policy.web_pid,
            self.policy.network_pid,
            now,
        )?;
        let r = self.replacement.as_mut().unwrap();
        r.consumed = true;
        // Exactly the same static sealed executable, no grant or args from UI.
        let fds = [
            r.web_ui.fd().map_err(|_| policy::SPAWN)?,
            r.web_net.fd().map_err(|_| policy::SPAWN)?,
        ];
        #[cfg(not(feature="private-wing-scoped-pair-audio"))]
        let launch=WingCohortLaunch::Web{core_id:state.ids.web,peer_core_id:state.ids.network,fds};
        #[cfg(feature="private-wing-scoped-pair-audio")]
        let launch=WingCohortLaunch::WebWithAudio{
            core_id:state.ids.web,peer_core_id:state.ids.network,
            fds:[fds[0],fds[1],self.audio.as_ref().ok_or(policy::PROTOCOL)?.reserve[1].fd().map_err(|_|policy::PROTOCOL)?],
        };
        let c = spawn("WebReplacement",dwm_wire::WEB,launch)
        .map_err(|_| policy::SPAWN)?;
        let new_pid = c.id();
        r.pending = Some(c); // preserve ownership before every fallible step
        #[cfg(feature="private-wing-scoped-pair-audio")]
        self.audio.as_mut().ok_or(policy::PROTOCOL)?.reserve[1].close().map_err(|_|policy::PROTOCOL)?;
        r.web_ui.close().map_err(|_| policy::PROTOCOL)?;
        r.web_net.close().map_err(|_| policy::PROTOCOL)?;
        let started = state.started(new_pid)?;
        r.transition = Some(state);
        // Real owner/initial Network and Web can exit during spawn. No success
        // response or grant if any state changed or a cancellation was queued.
        let mut buf = [0; policy::FRAME_LEN];
        if self.control.read(&mut buf) != libdunit::EAGAIN {
            return Err(policy::PROTOCOL);
        }
        if self.observe_replacement(None)? != Step::Wait {
            return Err(policy::PROTOCOL);
        }
        if self.control.send(&started) != started.len() as isize {
            return Err(policy::PROTOCOL);
        }
        let mut msg = String::from("WING-DWM-COHORT: replacement actual old=");
        push_u32(&mut msg, self.policy.web_pid);
        msg.push_str(" new=");
        push_u32(&mut msg, new_pid);
        msg.push_str(" network=");
        push_u32(&mut msg, self.policy.network_pid);
        log(&msg);
        Ok(())
    }

    fn observe_replacement(&mut self, b: Option<&[u8]>) -> core::result::Result<Step, u32> {
        self.ack();
        #[cfg(feature="private-wing-scoped-pair-audio")]
        if self.audio.as_mut().map(AudioOwner::graceful_observation)!=Some(graceful::Observation::Live){
            return Err(policy::MEMBER_EXIT);
        }
        let old = obs(&mut self.web);
        let net = obs(&mut self.network);
        let new = obs(&mut self.replacement.as_mut().ok_or(policy::PROTOCOL)?.pending);
        let now = now_ms().map_err(|_| policy::TIMEOUT)?;
        self.dwm_reports(now);
        if self.policy.phase != policy::Phase::Running {
            return Err(policy::PROTOCOL);
        }
        self.replacement
            .as_ref()
            .and_then(|r| r.transition.as_ref())
            .ok_or(policy::PROTOCOL)?
            .check(now, self.graceful_owner_live(), old, new, net, b)
    }
    pub(super) fn poll_replacement(&mut self) -> core::result::Result<(), u32> {
        let mut buf = [0; policy::FRAME_LEN];
        let n = self.control.read(&mut buf);
        let input = if n == libdunit::EAGAIN {
            None
        } else if n == buf.len() as isize {
            Some(&buf[..])
        } else {
            return Err(policy::PROTOCOL);
        };
        match self.observe_replacement(input)? {
            Step::Wait => {}
            Step::CommitReady => {
                let state = self
                    .replacement
                    .as_mut()
                    .unwrap()
                    .transition
                    .as_mut()
                    .unwrap();
                let reply = state.commit_ready_packet();
                if self.control.send(&reply) != reply.len() as isize {
                    return Err(policy::PROTOCOL);
                }
                state.commit_ready_sent();
            }
            Step::CleanOldWait => {
                // No raced abort queued since the last observations, and no
                // fresh extension of the one absolute deadline on EAGAIN.
                if self.control.read(&mut buf) != libdunit::EAGAIN
                    || self.observe_replacement(None)? != Step::CleanOldWait
                {
                    return Err(policy::PROTOCOL);
                }
                let r = self.replacement.as_mut().unwrap();
                let state = r.transition.as_ref().unwrap();
                let reply = state.old_reaped_packet();
                let sent = self.control.send(&reply);
                if sent == libdunit::EAGAIN {
                    return Ok(());
                }
                if sent != reply.len() as isize {
                    return Err(policy::PROTOCOL);
                }
                let actual = r.pending.take().unwrap();
                let old = self.policy.web_pid;
                self.policy.web_pid = actual.id();
                self.policy.ids = Some(state.ids);
                self.web = Some(actual);
                r.promoted = true;
                r.transition = None;
                let mut msg =
                    String::from("WING-DWM-COHORT: replacement old actual wait kind=0 code=0 old=");
                push_u32(&mut msg, old);
                msg.push_str(" new=");
                push_u32(&mut msg, self.policy.web_pid);
                msg.push_str(" network=");
                push_u32(&mut msg, self.policy.network_pid);
                log(&msg);
            }
        }
        Ok(())
    }
}
