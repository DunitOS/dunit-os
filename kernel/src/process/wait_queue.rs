//! Registration storage only: task/scheduler wake callbacks run after unlocking.
use super::ProcessId;
use crate::sync::SpinLock;
use alloc::vec::Vec;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum WaitKey {
    Timer,
    Ipc(ProcessId),
    /// Dunit-native futex key: threads share their owner's address space, so
    /// (owner, user virtual address of the word) uniquely names a futex word.
    Word {
        owner: ProcessId,
        addr: u64,
    },
    /// A pipe end, named by the global pipe-object id. Readers block here when
    /// the pipe is empty with writers still open; writers block when it is full
    /// with readers still open.
    Pipe(u64),
    Poll,
    /// An explicit IPC interest observes the owner's inbox. A persistent wait
    /// or a nested wait-set descriptor can also observe indirect readiness.
    WaitSet { inbox: Option<ProcessId>, indirect: bool },
}

impl WaitKey {
    pub(super) fn observes_ipc(&self, target: ProcessId) -> bool {
        match self {
            Self::Ipc(pid) => *pid == target,
            Self::WaitSet { inbox, indirect } => *indirect || *inbox == Some(target),
            Self::Timer | Self::Word { .. } | Self::Pipe(_) | Self::Poll => false,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct WaitEntry {
    pub(super) entity: ProcessId,
    pub(super) key: WaitKey,
    pub(super) deadline_ns: Option<u64>,
}

struct Registration {
    generation: u64,
    entry: WaitEntry,
}

#[derive(Clone, Copy)]
pub(crate) struct Checkpoint(u64);

pub(super) struct WaitQueue {
    entries: Vec<Registration>,
    next_generation: u64,
    notifications: u64,
    /// Lower bound on the next deadline. Removals can leave it stale until
    /// the first tick reaching it, when it is refreshed from live entries.
    next_deadline_ns: Option<u64>,
}

impl WaitQueue {
    pub(super) const fn new() -> Self {
        Self {
            entries: Vec::new(),
            next_generation: 0,
            notifications: 0,
            next_deadline_ns: None,
        }
    }

    pub(super) fn checkpoint(&self) -> Checkpoint {
        Checkpoint(self.notifications)
    }
    pub(super) fn changed(&self, checkpoint: Checkpoint) -> bool {
        self.notifications != checkpoint.0
    }

    pub(super) fn push(&mut self, entry: WaitEntry) -> u64 {
        if let Some(deadline) = entry.deadline_ns {
            self.next_deadline_ns = Some(self.next_deadline_ns.map_or(deadline, |old| old.min(deadline)));
        }
        let generation = self.next_generation;
        // Never reuse a generation: a callback may remove and re-register a PID.
        self.next_generation = generation
            .checked_add(1)
            .expect("wait generation exhausted");
        self.entries.push(Registration { generation, entry });
        generation
    }

    pub(super) fn remove_entity(&mut self, entity: ProcessId) {
        self.entries
            .retain(|registration| registration.entry.entity != entity);
    }
}

/// Wake only registrations present at the start of this pass, in FIFO order.
/// A callback may reenter, cancel or re-register without holding the queue lock.
/// No temporary batch allocation on the IRQ path. `max == 0` means all matches.
/// A checkpoint taken before the predicate is compared under this same lock
/// at admission; callbacks carry the selected registration identity.
pub(super) fn wake_matching(
    queue: &SpinLock<WaitQueue>,
    matches: impl Fn(&WaitEntry) -> bool,
    max: usize,
    wake: impl FnMut(WaitEntry, u64),
) -> usize {
    let cutoff = {
        let mut queue = queue.lock();
        // Publish even with no registrations: a producer may win the
        // predicate/check/register gap. Checkpoint admission observes it.
        queue.notifications = queue
            .notifications
            .checked_add(1)
            .expect("wait notification exhausted");
        queue.next_generation
    };
    wake_before(queue, cutoff, matches, max, wake)
}

pub(super) fn wake_due(
    queue: &SpinLock<WaitQueue>,
    now_ns: u64,
    wake: impl FnMut(WaitEntry, u64),
) -> usize {
    let cutoff = {
        let guard = queue.lock();
        if guard.next_deadline_ns.is_none_or(|deadline| deadline > now_ns) {
            return 0;
        }
        guard.next_generation
    };
    // Timed admission checks its own absolute deadline under the registration
    // lock. A clock tick does not change unrelated producer checkpoints.
    let woken = wake_before(queue, cutoff, |entry| {
        entry.deadline_ns.is_some_and(|deadline| deadline <= now_ns)
    }, 0, wake);
    let mut guard = queue.lock();
    guard.next_deadline_ns = guard.entries.iter().filter_map(|entry| entry.entry.deadline_ns).min();
    woken
}

fn wake_before(
    queue: &SpinLock<WaitQueue>,
    cutoff: u64,
    matches: impl Fn(&WaitEntry) -> bool,
    max: usize,
    mut wake: impl FnMut(WaitEntry, u64),
) -> usize {
    let mut woken = 0;
    while max == 0 || woken < max {
        let entry = {
            let mut queue = queue.lock();
            let index = queue.entries.iter().position(|registration| {
                registration.generation < cutoff && matches(&registration.entry)
            });
            index.map(|index| queue.entries.remove(index))
        };
        let Some(entry) = entry else {
            break;
        };
        wake(entry.entry, entry.generation);
        woken += 1;
    }
    woken
}
