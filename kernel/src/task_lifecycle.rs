//! Shared task lifecycle and execution-cleanup fence. The state is metadata,
//! not permission to enter hardware: a Ready or Blocked task can still have
//! an entered/returned admission. Owner locks and actual backing lifetime
//! remain the caller's responsibility.
use crate::execution_admission::{Admission, Ticket};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskState {
    /// Backing exists but an executable context has not been published.
    Prepared,
    /// Context is ready for an admission attempt.
    Ready,
    Running,
    Blocked,
    /// Admission closed. Exit status may still be fenced by cleanup.
    Dead,
    /// Execution backing has been retired and terminal ownership consumed.
    Reaped,
}

impl TaskState {
    /// Preserve the existing prepare/ELF-ready operation: no terminal
    /// record can become ready again.
    pub(crate) fn make_ready(self) -> Option<Self> {
        (!matches!(self, Self::Dead | Self::Reaped)).then_some(Self::Ready)
    }

    pub(crate) fn start(self) -> Option<Self> {
        (self == Self::Ready).then_some(Self::Running)
    }

    /// The caller has saved the native context and decided whether a real
    /// wait was registered. A retry or yield is Ready, not a fake park.
    pub(crate) fn suspend(self, blocked: bool) -> Option<Self> {
        (self == Self::Running).then_some(if blocked { Self::Blocked } else { Self::Ready })
    }

    /// The caller must also validate the exact wait registration generation.
    pub(crate) fn wake(self) -> Option<Self> {
        (self == Self::Blocked).then_some(Self::Ready)
    }

    /// The caller must close execution admission before publishing Dead.
    pub(crate) fn close(self) -> Option<Self> {
        (!matches!(self, Self::Dead | Self::Reaped)).then_some(Self::Dead)
    }

    /// The caller must already have released backing and any wait status.
    pub(crate) fn reap(self) -> Option<Self> {
        (self == Self::Dead).then_some(Self::Reaped)
    }
}

/// Existing x86 hardware-admission and post-return cleanup fence, independent
/// of process groups, cancellation codes, wait registrations or a scheduler.
pub(crate) struct ExecutionFence {
    admission: Admission,
    finalizing: bool,
}
impl Default for ExecutionFence {
    fn default() -> Self {
        Self::new()
    }
}
impl ExecutionFence {
    pub(crate) const fn new() -> Self {
        Self {
            admission: Admission::new(),
            finalizing: false,
        }
    }

    pub(crate) fn reserve(&mut self, cpu: usize) -> Option<Ticket> {
        if self.finalizing {
            return None;
        }
        self.admission.reserve(cpu)
    }

    pub(crate) fn start(&mut self, ticket: Ticket, cpu: usize) -> bool {
        !self.finalizing && self.admission.start(ticket, cpu)
    }

    /// Only after the architecture has restored its safe kernel continuation.
    pub(crate) fn returned(&mut self, ticket: Ticket) {
        self.admission.returned(ticket);
    }

    pub(crate) fn retire_returned(&mut self, cpu: usize) -> bool {
        self.admission.retire_returned(cpu)
    }

    pub(crate) fn release(&mut self, ticket: Ticket) -> bool {
        self.admission.release(ticket)
    }

    pub(crate) fn busy(&self) -> bool {
        self.admission.busy() || self.finalizing
    }

    pub(crate) fn finalizing(&self) -> bool {
        self.finalizing
    }

    pub(crate) fn admission_busy(&self) -> bool {
        self.admission.busy()
    }

    /// External cleanup can revoke merely Reserved admission, never an
    /// Active/Returned CPU. A local returned owner may keep its pin.
    pub(crate) fn begin_finalization(&mut self, returned_cpu: Option<usize>) -> bool {
        if self.finalizing || !self.admission.begin_retirement(returned_cpu) {
            return false;
        }
        self.finalizing = true;
        true
    }

    /// Caller-owned cleanup must already be complete, including any group
    /// policy fence. Releasing the HAL ticket alone cannot publish exit.
    pub(crate) fn complete_finalization(&mut self) -> bool {
        if !self.finalizing || self.admission.busy() {
            return false;
        }
        self.finalizing = false;
        true
    }

    pub(crate) fn retirement_blocked(&self) -> bool {
        self.entered() || self.finalizing
    }

    pub(crate) fn entered(&self) -> bool {
        self.admission.entered()
    }

    pub(crate) fn active_cpu(&self) -> Option<usize> {
        self.admission.active_cpu()
    }
}
