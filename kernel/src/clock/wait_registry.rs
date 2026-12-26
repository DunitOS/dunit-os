//! Shared wait-registration bookkeeping, independent of architecture,
//! scheduler, task identities and device interrupts. The owner serializes
//! these operations and runs callbacks only after releasing its lock.
//! Registrations are Copy so removal never executes an arbitrary destructor.
use alloc::vec::Vec;

pub(crate) trait TimedEntry: Copy {
    fn deadline(&self) -> Option<u64>;
}

#[derive(Clone, Copy)]
pub(crate) struct Registration<E> {
    pub(crate) generation: u64,
    pub(crate) entry: E,
}

#[derive(Clone, Copy)]
pub(crate) struct Checkpoint(u64);

pub(crate) struct Registry<E: TimedEntry> {
    entries: Vec<Registration<E>>,
    next_generation: u64,
    notifications: u64,
    // Lower bound, possibly stale after cancellation/removal. A due scan
    // refreshes under lock after its unlocked callbacks have returned.
    next_deadline_ns: Option<u64>,
}

impl<E: TimedEntry> Registry<E> {
    pub(crate) const fn new() -> Self {
        Self {
            entries: Vec::new(),
            next_generation: 0,
            notifications: 0,
            next_deadline_ns: None,
        }
    }

    pub(crate) fn checkpoint(&self) -> Checkpoint {
        Checkpoint(self.notifications)
    }

    pub(crate) fn changed(&self, checkpoint: Checkpoint) -> bool {
        self.notifications != checkpoint.0
    }

    /// Publish even when empty: a producer can win the predicate/check/
    /// register gap. A tick does not publish an unrelated notification.
    /// The cutoff covers only registrations present when the pass began.
    pub(crate) fn notify(&mut self) -> u64 {
        self.notifications = self
            .notifications
            .checked_add(1)
            .expect("wait notification exhausted");
        self.next_generation
    }

    #[cfg(any(target_arch = "aarch64", test))]
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    #[cfg(any(target_arch = "aarch64", test))]
    pub(crate) fn try_reserve_limit(&mut self, limit: usize) -> Option<()> {
        self.entries
            .try_reserve_exact(limit.checked_sub(self.entries.len())?)
            .ok()
    }

    #[cfg(any(target_arch = "x86_64", test))]
    pub(crate) fn push(&mut self, entry: E) -> u64 {
        self.insert(entry)
    }

    /// For an IRQ owner: preallocate *outside* its interrupt handler. A
    /// full queue fails before mutation or allocation, even if Vec happened
    /// to reserve more than the owner-authorized bound.
    #[cfg(any(target_arch = "aarch64", test))]
    pub(crate) fn try_push_bounded(&mut self, entry: E, limit: usize) -> Option<u64> {
        (self.entries.len() < limit && self.entries.len() < self.entries.capacity())
            .then(|| self.insert(entry))
    }

    fn insert(&mut self, entry: E) -> u64 {
        let generation = self.next_generation;
        // Never reuse an identity even if a callback reregisters the same
        // entity. Overflow is terminal rather than wrapping into a live ID.
        self.next_generation = generation
            .checked_add(1)
            .expect("wait generation exhausted");
        if let Some(deadline) = entry.deadline() {
            self.next_deadline_ns = Some(
                self.next_deadline_ns
                    .map_or(deadline, |old| old.min(deadline)),
            );
        }
        self.entries.push(Registration { generation, entry });
        generation
    }

    pub(crate) fn retain(&mut self, mut keep: impl FnMut(&Registration<E>) -> bool) {
        self.entries.retain(|entry| keep(entry));
    }

    /// A due scan has the same cutoff and FIFO selection as producer wake.
    /// The clock does not change producer checkpoints; timed admission must
    /// check its deadline under the registration lock.
    pub(crate) fn due_cutoff(&self, now: u64) -> Option<u64> {
        deadline_due(self.next_deadline_ns, now).then_some(self.next_generation)
    }

    pub(crate) fn take_before(
        &mut self,
        cutoff: u64,
        matches: impl Fn(&E) -> bool,
    ) -> Option<Registration<E>> {
        let index = self.entries.iter().position(|registration| {
            registration.generation < cutoff && matches(&registration.entry)
        })?;
        Some(self.entries.remove(index))
    }

    /// Refresh using all current registrations, including any created while
    /// callbacks ran unlocked. Hardware rearm may use this exact earliest
    /// value; the lazy lower bound is never itself a wake permission.
    pub(crate) fn refresh_deadline(&mut self) -> Option<u64> {
        self.next_deadline_ns = self.entries.iter().filter_map(|r| r.entry.deadline()).min();
        self.next_deadline_ns
    }
}

pub(crate) fn deadline_due(deadline: Option<u64>, now: u64) -> bool {
    deadline.is_some_and(|deadline| deadline <= now)
}
