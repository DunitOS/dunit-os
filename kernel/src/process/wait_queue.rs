//! Registration storage only: task/scheduler wake callbacks run after unlocking.
use super::ProcessId;
pub(crate) use crate::clock::wait_registry::Checkpoint;
use crate::clock::wait_registry::{deadline_due, Registry, TimedEntry};
use crate::sync::SpinLock;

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
    WaitSet {
        inbox: Option<ProcessId>,
        indirect: bool,
    },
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

impl TimedEntry for WaitEntry {
    fn deadline(&self) -> Option<u64> {
        self.deadline_ns
    }
}

pub(super) struct WaitQueue(Registry<WaitEntry>);
impl WaitQueue {
    pub(super) const fn new() -> Self {
        Self(Registry::new())
    }

    pub(super) fn checkpoint(&self) -> Checkpoint {
        self.0.checkpoint()
    }

    pub(super) fn changed(&self, checkpoint: Checkpoint) -> bool {
        self.0.changed(checkpoint)
    }

    pub(super) fn push(&mut self, entry: WaitEntry) -> u64 {
        self.0.push(entry)
    }

    pub(super) fn remove_entity(&mut self, entity: ProcessId) {
        self.0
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
        queue.0.notify()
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
        let Some(cutoff) = guard.0.due_cutoff(now_ns) else {
            return 0;
        };
        cutoff
    };
    // Timed admission checks its own absolute deadline under the registration
    // lock. A clock tick does not change unrelated producer checkpoints.
    let woken = wake_before(
        queue,
        cutoff,
        |entry| deadline_due(entry.deadline_ns, now_ns),
        0,
        wake,
    );
    let mut guard = queue.lock();
    guard.0.refresh_deadline();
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
            queue.0.take_before(cutoff, &matches)
        };
        let Some(entry) = entry else {
            break;
        };
        wake(entry.entry, entry.generation);
        woken += 1;
    }
    woken
}
