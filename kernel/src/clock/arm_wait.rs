//! Exclusive ARM boot-CPU deadline owner. Shared registration logic is also
//! used by the x86 scheduler. The bounded owner publishes completions, not
//! Process states; it never runs scheduler callbacks or allocates on IRQ.
//! All owner changes and hardware reprogramming occur with IRQs masked.
use super::{
    arm::{self, TimerAction},
    wait_registry::{deadline_due, Checkpoint, Registration, Registry, TimedEntry},
    Deadline,
};
use crate::{arch::local_irq, sync::IrqSafeSpinLock};

const LIMIT: usize = 8;
#[derive(Clone, Copy)]
pub(crate) struct Wait {
    pub(crate) token: u64,
    pub(crate) deadline_ns: u64,
}
impl TimedEntry for Wait {
    fn deadline(&self) -> Option<u64> {
        Some(self.deadline_ns)
    }
}

struct Owner {
    registry: Registry<Wait>,
    // Completed records remain charged against the same hard capacity
    // until the owner's non-IRQ path consumes them.
    ready: [Option<Registration<Wait>>; LIMIT],
    ready_len: usize,
}

static OWNER: IrqSafeSpinLock<Option<Owner>> = IrqSafeSpinLock::new(None);

pub(crate) fn active() -> bool {
    OWNER.lock().is_some()
}

/// Reserve all storage before handing ownership to the IRQ path.
pub(crate) fn begin() -> Option<()> {
    if local_irq::enabled() || arm::periodic_active() {
        return None;
    }
    let mut slot = OWNER.lock();
    if slot.is_some() {
        return None;
    }
    let mut registry = Registry::new();
    registry.try_reserve_limit(LIMIT)?;
    *slot = Some(Owner {
        registry,
        ready: [None; LIMIT],
        ready_len: 0,
    });
    Some(())
}

pub(crate) fn checkpoint() -> Option<Checkpoint> {
    Some(OWNER.lock().as_ref()?.registry.checkpoint())
}

/// An event producer has won the notification race even if no registration
/// existed. Admission rechecks the checkpoint under the same owner lock.
pub(crate) fn notify() -> Option<()> {
    if local_irq::enabled() {
        return None;
    }
    OWNER.lock().as_mut()?.registry.notify();
    Some(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Admission {
    Registered(u64),
    Retry,
    Full,
}

/// The caller's predicate snapshot is rechecked with the absolute deadline
/// under the lock. A retry means nothing entered the queue.
pub(crate) fn register(wait: Wait, checkpoint: Checkpoint) -> Option<Admission> {
    if local_irq::enabled() {
        return None;
    }
    let mut slot = OWNER.lock();
    let owner = slot.as_mut()?;
    if owner.registry.changed(checkpoint) || deadline_due(wait.deadline(), arm::now()?) {
        return Some(Admission::Retry);
    }
    if owner.registry.len().checked_add(owner.ready_len)? >= LIMIT {
        return Some(Admission::Full);
    }
    Some(Admission::Registered(
        owner.registry.try_push_bounded(wait, LIMIT)?,
    ))
}

/// Cancel only the named generation. A replacement using the same token
/// and a completion already selected by the IRQ cannot be cancelled by it.
pub(crate) fn cancel(generation: u64) -> Option<bool> {
    if local_irq::enabled() {
        return None;
    }
    let mut slot = OWNER.lock();
    let owner = slot.as_mut()?;
    let before = owner.registry.len();
    owner
        .registry
        .retain(|entry| entry.generation != generation);
    Some(owner.registry.len() != before)
}

impl Owner {
    fn next_action(&mut self) -> TimerAction {
        match self.registry.refresh_deadline() {
            None => TimerAction::Stop,
            Some(next) => match arm::deadline_compare(Deadline::at(next)) {
                Some(compare) => TimerAction::Rearm(compare),
                None => TimerAction::Invalid,
            },
        }
    }
}

/// Caller has quiesced the previous compare/PPI before changing the device.
/// Returns the exact earliest live deadline, never a cancelled cache entry.
pub(crate) fn rearm() -> Option<TimerAction> {
    if local_irq::enabled() {
        return None;
    }
    Some(OWNER.lock().as_mut()?.next_action())
}

/// Only called by the real GIC ACK/EOI path after stopping the timer source.
/// Drain the finite registrations present at this event in FIFO order;
/// each must be due in monotonic ns, even if a stale compare was delivered.
pub(crate) fn on_event() -> Option<TimerAction> {
    let mut slot = OWNER.lock();
    let owner = slot.as_mut()?;
    let Some(now) = arm::now() else {
        return Some(TimerAction::Invalid);
    };
    if let Some(cutoff) = owner.registry.due_cutoff(now) {
        while let Some(entry) = owner
            .registry
            .take_before(cutoff, |wait| deadline_due(wait.deadline(), now))
        {
            if owner.ready_len == LIMIT {
                return Some(TimerAction::Invalid);
            }
            owner.ready[owner.ready_len] = Some(entry);
            owner.ready_len += 1;
        }
    }
    Some(owner.next_action())
}

pub(crate) fn take_ready() -> Option<Registration<Wait>> {
    if local_irq::enabled() {
        return None;
    }
    let mut slot = OWNER.lock();
    let owner = slot.as_mut()?;
    if owner.ready_len == 0 {
        return None;
    }
    let entry = owner.ready[0].take()?;
    owner.ready.copy_within(1..owner.ready_len, 0);
    owner.ready_len -= 1;
    owner.ready[owner.ready_len] = None;
    Some(entry)
}

/// Must be called after hardware quiesce. Deallocation stays on the boot
/// stack, never inside IRQ dispatch. Return true only if all work completed.
pub(crate) fn retire() -> Option<bool> {
    if local_irq::enabled() {
        return None;
    }
    let owner = OWNER.lock().take()?;
    Some(owner.registry.len() == 0 && owner.ready_len == 0)
}
