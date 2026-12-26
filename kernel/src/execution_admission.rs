//! CPU-bound hardware execution ownership, independent of task lifecycle.
//! Each instance protects one register/backing owner. The caller must hold
//! its owner lock for metadata transitions, verify owner identity separately
//! (x86 pins the Arc in its registry), and release that lock before HAL.
//! Neither a ticket nor its generation is a global task identity.

#[must_use = "an admission ticket must be returned or released by its owner"]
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

pub(crate) struct Admission {
    generation: u64,
    held: Option<(Ticket, Phase)>,
}

impl Default for Admission {
    fn default() -> Self {
        Self::new()
    }
}

impl Admission {
    pub(crate) const fn new() -> Self {
        Self {
            generation: 0,
            held: None,
        }
    }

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
        if ticket.cpu != cpu || self.held != Some((ticket, Phase::Reserved)) {
            return false;
        }
        self.held = Some((ticket, Phase::Active));
        true
    }

    /// Only after the architecture has restored its safe kernel continuation.
    pub(crate) fn returned(&mut self, ticket: Ticket) {
        assert_eq!(
            self.held,
            Some((ticket, Phase::Active)),
            "invalid HAL return owner"
        );
        self.held = Some((ticket, Phase::Returned));
    }

    /// Local owner teardown after HAL. An Active CPU cannot retire its owner.
    pub(crate) fn retire_returned(&mut self, cpu: usize) -> bool {
        if !matches!(self.held, Some((ticket, Phase::Returned)) if ticket.cpu == cpu) {
            return false;
        }
        self.held = None;
        true
    }

    /// Abandon a Reserved admission, or release an already Returned admission.
    /// A live HAL context must never lose its pin through this operation.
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
        self.held.is_some()
    }

    pub(crate) fn entered(&self) -> bool {
        matches!(self.held, Some((_, Phase::Active | Phase::Returned)))
    }

    pub(crate) fn active_cpu(&self) -> Option<usize> {
        match self.held {
            Some((ticket, Phase::Active)) => Some(ticket.cpu),
            _ => None,
        }
    }

    /// Before entering process finalization: an external cleanup may revoke
    /// Reserved admission, never Active/Returned. A local cleanup that already
    /// owns a Returned admission can keep it until its backing is detached.
    /// Finalization/group policy remains the caller's separate registry fence.
    pub(crate) fn begin_retirement(&mut self, returned_cpu: Option<usize>) -> bool {
        match (returned_cpu, self.held) {
            (Some(cpu), Some((ticket, Phase::Returned))) if ticket.cpu == cpu => {}
            (None, None | Some((_, Phase::Reserved))) => self.held = None,
            _ => return false,
        }
        true
    }
}
