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

pub(crate) struct PrivateExecution {
    fence: ExecutionFence,
    state: TaskState,
    returned: Option<Ticket>,
    cpu: usize,
    returns: u32,
    resumes: u32,
    _cpu_bound: PhantomData<*mut ()>,
}

pub(crate) struct LifecycleReport {
    pub(crate) returns: u32,
    pub(crate) resumes: u32,
}

impl PrivateExecution {
    pub(crate) fn acquire() -> Option<Self> {
        if local_irq::enabled() {
            return None;
        }
        let cpu = crate::bootstrap::heap_runtime::cpu_index();
        OWNER
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()?;
        Some(Self {
            fence: ExecutionFence::new(),
            state: TaskState::Ready,
            returned: None,
            cpu,
            returns: 0,
            resumes: 0,
            _cpu_bound: PhantomData,
        })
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
        assert!(OWNER.swap(false, Ordering::Release));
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
