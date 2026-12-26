//! Private bootstrap ownership, not a scheduler or Process record. Only the
//! admitted BSP can hold this gate. A scoped fixture keeps the common Returned
//! admission through actual syscall/fault/IRQ validation, and keeps its cleanup
//! fence closed until the caller retires the real user-root/watchdog/resources.
use crate::{
    arch::local_irq,
    execution_admission::Ticket,
    task_lifecycle::{ExecutionFence, TaskState},
};
use core::{
    marker::PhantomData,
    sync::atomic::{AtomicBool, Ordering},
};

static OWNER: AtomicBool = AtomicBool::new(false);

/// One admitted boot CPU may host a single fixture or a finite session.
/// Per-task fences are separate: an owner is not itself a task ticket.
struct CpuGate {
    cpu: usize,
    _cpu_bound: PhantomData<*mut ()>,
}
impl CpuGate {
    fn acquire() -> Option<Self> {
        if local_irq::enabled() {
            return None;
        }
        let cpu = crate::bootstrap::heap_runtime::cpu_index();
        OWNER
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()?;
        Some(Self {
            cpu,
            _cpu_bound: PhantomData,
        })
    }
}
impl Drop for CpuGate {
    fn drop(&mut self) {
        assert!(!local_irq::enabled());
        assert_eq!(crate::bootstrap::heap_runtime::cpu_index(), self.cpu);
        assert!(OWNER.swap(false, Ordering::Release));
    }
}

pub(crate) struct PrivateExecution {
    fence: ExecutionFence,
    state: TaskState,
    returned: Option<Ticket>,
    cpu: usize,
    returns: u32,
    resumes: u32,
    // Standalone fixture owns its gate. Session-local task entries are
    // private to SwitchSession, which holds a single gate until all retire.
    _gate: Option<CpuGate>,
    _cpu_bound: PhantomData<*mut ()>,
}

pub(crate) struct LifecycleReport {
    pub(crate) returns: u32,
    pub(crate) resumes: u32,
}

impl PrivateExecution {
    fn new(cpu: usize, gate: Option<CpuGate>) -> Self {
        Self {
            fence: ExecutionFence::new(),
            state: TaskState::Ready,
            returned: None,
            cpu,
            returns: 0,
            resumes: 0,
            _gate: gate,
            _cpu_bound: PhantomData,
        }
    }

    pub(crate) fn acquire() -> Option<Self> {
        let gate = CpuGate::acquire()?;
        Some(Self::new(gate.cpu, Some(gate)))
    }

    /// Declare after actual fixture resources. On any early return the
    /// scope closes admission before those resources are destroyed; the
    /// outer owner remains live until *after* their destructors.
    pub(crate) fn scope(&mut self) -> TrialScope<'_> {
        assert!(self.state == TaskState::Ready && !self.fence.busy());
        TrialScope(self)
    }

    fn assert_cpu(&self) {
        assert!(!local_irq::enabled());
        assert!(OWNER.load(Ordering::Acquire));
        assert_eq!(crate::bootstrap::heap_runtime::cpu_index(), self.cpu);
    }

    /// Called only when the trusted trap handler authorized continuation.
    /// No new hardware reservation can be admitted while Returned is held.
    pub(super) fn resume_ready(&mut self) -> Option<()> {
        self.assert_cpu();
        if let Some(ticket) = self.returned {
            let ready = self.state.suspend(false)?;
            assert!(self.fence.entered() && self.fence.active_cpu().is_none());
            assert!(self.fence.reserve(self.cpu).is_none());
            if !self.fence.release(ticket) {
                return None;
            }
            self.returned = None;
            self.state = ready;
            self.resumes = self.resumes.checked_add(1)?;
        }
        (self.state == TaskState::Ready && !self.fence.busy()).then_some(())
    }

    pub(super) fn reserve_slice(&mut self) -> Option<Ticket> {
        self.resume_ready()?;
        self.fence.reserve(self.cpu)
    }

    pub(super) fn abandon_reservation(&mut self, ticket: Ticket) {
        self.assert_cpu();
        assert_eq!(self.state, TaskState::Ready);
        assert!(self.fence.release(ticket));
    }

    pub(super) fn start_slice(&mut self, ticket: Ticket) {
        self.assert_cpu();
        let running = self.state.start().expect("private owner ready");
        assert!(self.fence.start(ticket, self.cpu));
        assert!(self.fence.entered() && self.fence.active_cpu() == Some(self.cpu));
        self.state = running;
    }

    pub(super) fn returned_slice(&mut self, ticket: Ticket) {
        self.assert_cpu();
        assert_eq!(self.state, TaskState::Running);
        assert!(self.returned.is_none());
        self.fence.returned(ticket);
        assert!(self.fence.entered() && self.fence.active_cpu().is_none());
        assert!(self.fence.reserve(self.cpu).is_none());
        self.returned = Some(ticket);
        self.returns = self.returns.checked_add(1).expect("private trap count");
    }

    fn close(&mut self) {
        self.assert_cpu();
        let dead = self.state.close().expect("private owner not terminal");
        let returned_cpu = self.returned.map(|_| self.cpu);
        assert!(self.fence.begin_finalization(returned_cpu));
        self.state = dead;
        assert!(self.fence.finalizing() && self.fence.busy());
    }

    /// The caller has stopped the timer, released native-context backing and
    /// closed actual resource grants. Retire the HAL ticket, then the cleanup
    /// fence. The state still forbids another admission even after release.
    pub(crate) fn finish_cleanup(&mut self) -> Option<LifecycleReport> {
        self.assert_cpu();
        let reaped = self.state.reap()?;
        if !self.fence.finalizing() {
            return None;
        }
        if self.returned.is_some() {
            assert!(self.fence.retire_returned(self.cpu));
            self.returned = None;
        }
        assert!(self.fence.busy());
        assert!(self.fence.reserve(self.cpu).is_none());
        assert!(self.fence.complete_finalization());
        self.state = reaped;
        Some(LifecycleReport {
            returns: self.returns,
            resumes: self.resumes,
        })
    }
}

/// A compatibility single-slice caller owns its own backing lifetime. It
/// releases the Returned ticket back to Ready and makes no terminal claim.
/// The scoped trial uses finalization and explicit cleanup instead.
impl Drop for PrivateExecution {
    fn drop(&mut self) {
        self.assert_cpu();
        if self.fence.finalizing() {
            // Failure path: declaration order guarantees the fixture scope
            // closed first and all its actual resources were dropped next.
            self.finish_cleanup().expect("private owner cleanup");
        }
        assert!(!self.fence.busy() && self.returned.is_none());
        assert!(matches!(self.state, TaskState::Ready | TaskState::Reaped));
    }
}

pub(crate) struct TrialScope<'a>(&'a mut PrivateExecution);
impl TrialScope<'_> {
    pub(super) fn owner(&mut self) -> &mut PrivateExecution {
        self.0
    }
}
impl Drop for TrialScope<'_> {
    fn drop(&mut self) {
        self.0.close();
    }
}

/// Two real isolated user contexts may share this one BSP owner. Each task
/// has its own lifecycle/fence. The session serializes selected hardware
/// admission; the caller must publish Ready or fully retire the selected
/// Returned task before selecting another. No task/Process scheduler policy.
pub(crate) struct SwitchSession {
    tasks: [PrivateExecution; 2],
    selected: Option<usize>,
    // Drop task cleanup fences before releasing the CPU gate.
    _gate: CpuGate,
}
impl SwitchSession {
    pub(crate) fn acquire() -> Option<Self> {
        let gate = CpuGate::acquire()?;
        Some(Self {
            tasks: [
                PrivateExecution::new(gate.cpu, None),
                PrivateExecution::new(gate.cpu, None),
            ],
            selected: None,
            _gate: gate,
        })
    }

    /// As for a single fixture, declare the scope *after* actual address
    /// spaces and resources, so cancellation closes admission before drop.
    pub(crate) fn scope(&mut self) -> SwitchScope<'_> {
        assert!(self.selected.is_none());
        assert!(self
            .tasks
            .iter()
            .all(|t| t.state == TaskState::Ready && !t.fence.busy()));
        SwitchScope(self)
    }
}

pub(crate) struct SwitchScope<'a>(&'a mut SwitchSession);
impl SwitchScope<'_> {
    pub(crate) fn ready(&self, slot: usize) -> bool {
        self.0.selected.is_none()
            && self
                .0
                .tasks
                .get(slot)
                .is_some_and(|t| t.state == TaskState::Ready && !t.fence.busy())
    }

    pub(super) fn entry_owner(&mut self, slot: usize) -> Option<&mut PrivateExecution> {
        if !self.ready(slot) || self.0.tasks.iter().any(|t| t.fence.entered()) {
            return None;
        }
        self.0.selected = Some(slot);
        self.0.tasks.get_mut(slot)
    }

    /// Trusted dispatcher selected a real Yield or preemption. Release only
    /// that task's Returned ticket, which makes the next queue publication
    /// and hardware selection possible. No other task can be selected first.
    pub(crate) fn publish_ready(&mut self, slot: usize) -> Option<()> {
        if self.0.selected != Some(slot) {
            return None;
        }
        let t = self.0.tasks.get_mut(slot)?;
        if t.returned.is_none() || t.state != TaskState::Running {
            return None;
        }
        t.resume_ready()?;
        self.0.selected = None;
        Some(())
    }

    /// Trusted terminal trap. Retain the Returned pin through that task's
    /// actual backing destruction; do not admit the next task beforehand.
    pub(crate) fn close_selected(&mut self, slot: usize) -> Option<()> {
        if self.0.selected != Some(slot) {
            return None;
        }
        let t = self.0.tasks.get_mut(slot)?;
        if t.returned.is_none() || t.state != TaskState::Running {
            return None;
        }
        t.close();
        Some(())
    }

    pub(crate) fn finish_retirement(&mut self, slot: usize) -> Option<LifecycleReport> {
        if self.0.selected != Some(slot) {
            return None;
        }
        let report = self.0.tasks.get_mut(slot)?.finish_cleanup()?;
        self.0.selected = None;
        Some(report)
    }

    pub(crate) fn retired(&self) -> bool {
        self.0.selected.is_none()
            && self
                .0
                .tasks
                .iter()
                .all(|t| t.state == TaskState::Reaped && !t.fence.busy())
    }
}
impl Drop for SwitchScope<'_> {
    fn drop(&mut self) {
        for t in &mut self.0.tasks {
            if !matches!(t.state, TaskState::Dead | TaskState::Reaped) {
                t.close();
            }
        }
        // On failure the actual backing destructor runs next, then the
        // session's per-task Drop completes pending terminal fences.
    }
}
