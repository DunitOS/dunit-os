use super::{ProcessError, ProcessId};
pub(super) use crate::runnable_queue::ReadyPreference;
use crate::runnable_queue::RunnableQueue;
use crate::sync::SpinLock;

#[path = "scheduler_idle.rs"]
mod idle;
pub(super) use idle::notify_ready;
pub(crate) use idle::{halt_if, record_wake};

// Storage and observation identities are common. Process readiness checks,
// HAL admission and wake notification remain in this architecture's owner.
type Scheduler = RunnableQueue<ProcessId>;

static SCHEDULER: SpinLock<Option<Scheduler>> = SpinLock::new(None);

pub fn init() {
    *SCHEDULER.lock() = Some(Scheduler::new());
    crate::memory::serial_write(
        "[SCHED] UP round-robin init: timer-preemption=on fpu=fxsave smp=off\r\n",
    );
}

fn with_scheduler_mut<R>(f: impl FnOnce(&mut Scheduler) -> R) -> Option<R> {
    #[cfg(feature = "boot-smoke-tests")]
    if let Some(started) = super::scheduler_profile::queue_stamp() {
        let immediate = SCHEDULER.try_lock();
        let contended = immediate.is_none();
        let mut guard = immediate.unwrap_or_else(|| SCHEDULER.lock());
        let acquired = super::scheduler_profile::local_ticks();
        let depth = guard.as_ref().map_or(0, Scheduler::len);
        let result = guard.as_mut().map(f);
        drop(guard);
        super::scheduler_profile::record_queue(started, acquired, contended, depth);
        return result;
    }
    SCHEDULER.lock().as_mut().map(f)
}

fn with_scheduler<R>(f: impl FnOnce(&Scheduler) -> R) -> Option<R> {
    with_scheduler_mut(|scheduler| f(scheduler))
}

pub fn enqueue_ready(pid: ProcessId) -> Result<(), ProcessError> {
    // Queue -> process-table acquisition is forbidden. Ready state may become
    // stale later; dispatch validates it again before using a queue candidate.
    let preference = super::runnable_preference(pid).ok_or(ProcessError::NotRunnable)?;
    with_scheduler_mut(|scheduler| scheduler.enqueue(pid, preference))
        .ok_or(ProcessError::SchedulerUnavailable)?;
    idle::notify_ready();
    Ok(())
}

/// Both tasks have passed the installed boot pair's private context checks.
/// Reserve before changing the queue and publish together; no AP can observe
/// a half-published pair. Queue lock never nests process registry access.
pub(super) fn enqueue_installed_pair(parent: ProcessId, child: ProcessId) -> Result<(), ProcessError> {
    let p=super::runnable_preference(parent).ok_or(ProcessError::NotRunnable)?;
    let c=super::runnable_preference(child).ok_or(ProcessError::NotRunnable)?;
    with_scheduler_mut(|scheduler| {
        let limit=scheduler.len().checked_add(2).ok_or(ProcessError::NotRunnable)?;
        scheduler.try_reserve_limit(limit).ok_or(ProcessError::NotRunnable)?;
        scheduler.enqueue(parent,p);
        scheduler.enqueue(child,c);
        Ok(())
    }).ok_or(ProcessError::SchedulerUnavailable)??;
    idle::notify_ready();
    Ok(())
}

pub fn remove(pid: ProcessId) {
    let _ = with_scheduler_mut(|scheduler| scheduler.remove(pid));
}

fn pick_next(excluded: Option<ProcessId>) -> Option<ProcessId> {
    // Bounded, allocation-free traversal. Generations protect queue identity
    // across unlocked checks.
    let budget = ready_len();
    let cpu = crate::cpu::index();
    for _ in 0..budget {
        let candidate =
            with_scheduler_mut(|scheduler| scheduler.next_candidate(cpu, excluded)).flatten()?;
        let runnable = super::is_pid_runnable(candidate.id);
        if !runnable {
            let _ = with_scheduler_mut(|scheduler| scheduler.remove_candidate(candidate));
        } else if Some(candidate.id) != excluded
            && with_scheduler(|scheduler| scheduler.contains(candidate)).unwrap_or(false)
        {
            return Some(candidate.id);
        }
    }
    None
}

pub fn pick_next_candidate() -> Option<ProcessId> {
    pick_next(None)
}

pub fn pick_next_candidate_excluding(pid: ProcessId) -> Option<ProcessId> {
    pick_next(Some(pid))
}

pub fn ready_len() -> usize {
    with_scheduler(|scheduler| scheduler.len()).unwrap_or(0)
}

/// A readiness observation, not an atomic SMP Ready -> Running claim.
pub fn has_ready_tasks() -> bool {
    let Some((len, generation)) = with_scheduler(|scheduler| scheduler.snapshot()) else {
        return false;
    };
    for index in 0..len {
        let candidate = with_scheduler(|scheduler| scheduler.candidate_at(index)).flatten();
        if let Some(candidate) = candidate {
            if super::is_pid_runnable(candidate.id)
                && with_scheduler(|scheduler| scheduler.contains(candidate)).unwrap_or(false)
            {
                return true;
            }
        }
    }
    // A concurrent deletion can shift a runnable entry behind the scan.
    // Retry the idle decision whenever the queue changed during observation.
    with_scheduler(|scheduler| scheduler.snapshot().1 != generation).unwrap_or(false)
}
