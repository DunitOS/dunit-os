//! Execution-ticket state, always protected by the registry lock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Ticket {
    generation: u64,
    cpu: usize,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Reserved,
    Active,
    Returned,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum GroupCleanup {
    Unwinding,
    Waiting,
}

/// Metadata protected by the registry lock, independent of lifecycle state.
/// Ready/Blocked can be published while the previous CPU still owns HAL/FPU.
#[derive(Default)]
pub(crate) struct State {
    generation: u64,
    held: Option<(Ticket, Phase)>,
    finalizing: bool,
    group_cleanup: Option<GroupCleanup>,
    pending_cancel: Option<i32>,
}
impl State {
    pub(crate) fn reserve(&mut self, cpu: usize) -> Option<Ticket> {
        if self.busy() {
            return None;
        }
        self.generation = self
            .generation
            .checked_add(1)
            .expect("execution generation exhausted");
        let ticket = Ticket {
            generation: self.generation,
            cpu,
        };
        self.held = Some((ticket, Phase::Reserved));
        Some(ticket)
    }
    pub(crate) fn start(&mut self, ticket: Ticket, cpu: usize) -> bool {
        if self.finalizing || ticket.cpu != cpu || self.held != Some((ticket, Phase::Reserved)) {
            return false;
        }
        self.held = Some((ticket, Phase::Active));
        true
    }
    pub(crate) fn returned(&mut self, ticket: Ticket) {
        assert_eq!(
            self.held,
            Some((ticket, Phase::Active)),
            "invalid HAL return owner"
        );
        self.held = Some((ticket, Phase::Returned));
    }
    /// Local thread teardown has finished after HAL returned. Permit detaching
    /// its object/status atomically; a still-active CPU must never pass here.
    pub(crate) fn retire_returned(&mut self, cpu: usize) -> bool {
        if !matches!(self.held, Some((ticket, Phase::Returned)) if ticket.cpu == cpu) {
            return false;
        }
        self.held = None;
        true
    }
    /// Thread cancelled prior to HAL return: `begin_finalization(None)` already
    /// cleared any Reserved admission, so require finalizing with no entered CPU.
    pub(crate) fn retire_cancelled(&mut self) -> bool {
        self.finalizing && !self.entered()
    }
    pub(crate) fn release(&mut self, ticket: Ticket) -> bool {
        if self.held.map(|held| held.0) != Some(ticket)
            || self.held == Some((ticket, Phase::Active))
        {
            return false;
        }
        self.held = None;
        true
    }
    pub(crate) fn busy(&self) -> bool {
        self.held.is_some() || self.finalizing
    }
    pub(crate) fn finalizing(&self) -> bool {
        self.finalizing
    }
    pub(crate) fn defer_group_cleanup(&mut self) {
        assert!(self.finalizing && self.group_cleanup.is_none());
        self.group_cleanup = Some(GroupCleanup::Unwinding);
    }
    pub(crate) fn group_cleanup_pending(&self) -> bool {
        self.group_cleanup.is_some()
    }
    pub(crate) fn release_group_dispatch(&mut self) {
        assert!(self.group_cleanup == Some(GroupCleanup::Unwinding) && self.held.is_none());
        self.group_cleanup = Some(GroupCleanup::Waiting);
    }
    pub(crate) fn claim_group_cleanup(&mut self) -> bool {
        if self.group_cleanup != Some(GroupCleanup::Waiting) {
            return false;
        }
        self.group_cleanup = None;
        true
    }
    /// Cleanup is a separate ownership interval after hardware return. An
    /// external finalizer may revoke Reserved admission, never Active/Returned.
    pub(crate) fn begin_finalization(&mut self, returned_cpu: Option<usize>) -> bool {
        if self.finalizing {
            return false;
        }
        match (returned_cpu, self.held) {
            (Some(cpu), Some((ticket, Phase::Returned))) if ticket.cpu == cpu => {}
            (None, None | Some((_, Phase::Reserved))) => {
                self.held = None;
            }
            _ => return false,
        }
        self.finalizing = true;
        self.pending_cancel = None;
        true
    }
    /// Publishing a waitable result requires all dispatch backing to have been
    /// released. Lease drop clears held, but cannot clear the cleanup fence.
    pub(crate) fn complete_finalization(&mut self) -> bool {
        if !self.finalizing || self.held.is_some() || self.group_cleanup_pending() {
            return false;
        }
        self.finalizing = false;
        true
    }
    pub(crate) fn retirement_blocked(&self) -> bool {
        self.entered() || self.finalizing
    }
    /// Reserved frames may be revoked by retirement; entered frames must finish
    /// their HAL return and dispatcher bookkeeping before external retirement.
    pub(crate) fn entered(&self) -> bool {
        matches!(self.held, Some((_, Phase::Active | Phase::Returned)))
    }
    /// Sticky cancellation signal for tasks/groups currently held inside HAL.
    pub(crate) fn request_cancel(&mut self, code: i32) {
        self.pending_cancel.get_or_insert(code);
    }
    pub(crate) fn pending_cancel(&self) -> Option<i32> {
        self.pending_cancel
    }
    pub(crate) fn active_cpu(&self) -> Option<usize> {
        match self.held {
            Some((ticket, Phase::Active)) => Some(ticket.cpu),
            _ => None,
        }
    }
}
