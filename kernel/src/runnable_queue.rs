//! Runnable observation storage shared by architectures. A candidate is a
//! generation-tagged observation, never an execution lease or authority to
//! enter user mode. Callers serialize queue mutations and validate actual
//! task/admission state outside the queue lock.
use alloc::vec::Vec;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Candidate<I> {
    pub(crate) id: I,
    generation: u64,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct ReadyPreference {
    pub(crate) last_cpu: Option<usize>,
    pub(crate) woken: bool,
}

impl ReadyPreference {
    fn score(self, cpu: usize) -> u8 {
        u8::from(self.woken) * 2 + u8::from(self.last_cpu == Some(cpu))
    }
}

struct Entry<I> {
    candidate: Candidate<I>,
    preference: ReadyPreference,
    deferred: bool,
}

const LOOKAHEAD: usize = 4;

/// Keep the existing round-robin cursor and bounded wake/locality boost.
/// Duplicate publication refreshes identity without losing its deferral
/// protection; stale observations cannot delete a republished identity.
pub(crate) struct RunnableQueue<I: Copy + Eq> {
    ready_queue: Vec<Entry<I>>,
    cursor: usize,
    generation: u64,
}

impl<I: Copy + Eq> RunnableQueue<I> {
    pub(crate) const fn new() -> Self {
        Self {
            ready_queue: Vec::new(),
            cursor: 0,
            generation: 0,
        }
    }

    fn advance_generation(&mut self) {
        self.generation = self
            .generation
            .checked_add(1)
            .expect("scheduler generation exhausted");
    }

    #[cfg(any(target_arch = "aarch64", target_arch = "x86_64", test))]
    pub(crate) fn try_reserve_limit(&mut self, limit: usize) -> Option<()> {
        self.ready_queue
            .try_reserve_exact(limit.checked_sub(self.ready_queue.len())?)
            .ok()
    }

    /// The existing x86 scheduler retains its allocation semantics.
    #[cfg(any(target_arch = "x86_64", test))]
    pub(crate) fn enqueue(&mut self, id: I, preference: ReadyPreference) {
        self.publish(id, preference);
    }

    /// Fixed-limit callers pre-reserve storage outside critical paths. A
    /// duplicate may refresh its generation even at full capacity; a new
    /// entry cannot grow the storage or advance identity on rejection.
    #[cfg(any(target_arch = "aarch64", test))]
    pub(crate) fn try_enqueue_bounded(
        &mut self,
        id: I,
        preference: ReadyPreference,
        limit: usize,
    ) -> Option<Candidate<I>> {
        let present = self
            .ready_queue
            .iter()
            .any(|entry| entry.candidate.id == id);
        if self.len() > limit
            || (!present && (self.len() >= limit || self.len() >= self.ready_queue.capacity()))
        {
            return None;
        }
        Some(self.publish(id, preference))
    }

    fn publish(&mut self, id: I, preference: ReadyPreference) -> Candidate<I> {
        self.advance_generation();
        let candidate = Candidate {
            id,
            generation: self.generation,
        };
        // A picker may still hold the old observation outside the owner lock.
        if let Some(entry) = self
            .ready_queue
            .iter_mut()
            .find(|entry| entry.candidate.id == id)
        {
            entry.candidate = candidate;
            entry.preference = preference;
        } else {
            self.ready_queue.push(Entry {
                candidate,
                preference,
                deferred: false,
            });
        }
        candidate
    }

    pub(crate) fn remove_candidate(&mut self, candidate: Candidate<I>) -> bool {
        if let Some(index) = self
            .ready_queue
            .iter()
            .position(|entry| entry.candidate == candidate)
        {
            self.ready_queue.remove(index);
            self.advance_generation();
            // The picker already advanced past this entry. Removing it must
            // adjust the cursor rather than skip its successor.
            if index < self.cursor {
                self.cursor -= 1;
            }
            true
        } else {
            false
        }
    }

    #[cfg(any(target_arch = "x86_64", test))]
    pub(crate) fn remove(&mut self, id: I) {
        if let Some(candidate) = self
            .ready_queue
            .iter()
            .find(|entry| entry.candidate.id == id)
            .map(|entry| entry.candidate)
        {
            self.remove_candidate(candidate);
        }
    }

    pub(crate) fn next_candidate(
        &mut self,
        cpu: usize,
        excluded: Option<I>,
    ) -> Option<Candidate<I>> {
        if self.ready_queue.is_empty() {
            return None;
        }
        if self.cursor >= self.ready_queue.len() {
            self.cursor = 0;
        }
        let head = self.cursor;
        let first = &self.ready_queue[head];
        if !first.deferred {
            let mut best = head;
            let mut score = first.preference.score(cpu);
            // Bound preference lookahead. A displaced entry is protected
            // until its next selection, just as on the original x86 queue.
            for offset in 1..LOOKAHEAD.min(self.ready_queue.len()) {
                let index = (head + offset) % self.ready_queue.len();
                let entry = &self.ready_queue[index];
                let next_score = entry.preference.score(cpu);
                if Some(entry.candidate.id) != excluded && next_score > score {
                    best = index;
                    score = next_score;
                }
            }
            if best != head {
                self.ready_queue[head].deferred = true;
                self.ready_queue.swap(head, best);
                self.advance_generation();
            }
        }
        // Exclusion is still a caller-side readiness check. Traversing an
        // excluded head cannot delete it; the outer picker advances as before.
        let candidate = self.ready_queue[head].candidate;
        self.cursor += 1;
        Some(candidate)
    }

    pub(crate) fn contains(&self, candidate: Candidate<I>) -> bool {
        self.ready_queue
            .iter()
            .any(|entry| entry.candidate == candidate)
    }

    pub(crate) fn len(&self) -> usize {
        self.ready_queue.len()
    }

    #[cfg(any(target_arch = "x86_64", test))]
    pub(crate) fn snapshot(&self) -> (usize, u64) {
        (self.len(), self.generation)
    }

    pub(crate) fn candidate_at(&self, index: usize) -> Option<Candidate<I>> {
        self.ready_queue.get(index).map(|entry| entry.candidate)
    }
}
