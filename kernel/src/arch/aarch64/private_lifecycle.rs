//! Private bootstrap ownership, not a scheduler or Process record. Only the
//! admitted BSP can hold this gate. A scoped fixture keeps the common Returned
//! admission through actual syscall/fault/IRQ validation, and keeps its cleanup
//! fence closed until the caller retires the real user-root/watchdog/resources.
use crate::{
    arch::local_irq,
    execution_admission::Ticket,
    task_identity::{BoundedRegistry, IdentitySequence, TaskIdentity},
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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

    /// Suspend only after real hardware return, retaining the ticket until
    /// the trusted dispatcher has either made Ready or registered a wait.
    fn suspend_returned(&mut self, blocked: bool) -> Option<()> {
        self.assert_cpu();
        let ticket = self.returned?;
        let state = self.state.suspend(blocked)?;
        let resumes = self.resumes.checked_add(1)?;
        assert!(self.fence.entered() && self.fence.active_cpu().is_none());
        assert!(self.fence.reserve(self.cpu).is_none());
        if !self.fence.release(ticket) {
            return None;
        }
        self.returned = None;
        self.state = state;
        self.resumes = resumes;
        Some(())
    }

    /// Called only when the trusted trap handler authorized continuation.
    /// No new hardware reservation can be admitted while Returned is held.
    pub(super) fn resume_ready(&mut self) -> Option<()> {
        self.assert_cpu();
        if self.returned.is_some() {
            self.suspend_returned(false)?;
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

/// A private bootstrap registry has the same non-recycling identity
/// primitive as x86 task allocation. These are kernel-private identities,
/// not publicly discoverable PIDs, or a capability to reap another owner.
static IDENTITIES: IdentitySequence = IdentitySequence::new();
const LIMIT: usize = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TaskExit {
    pub(crate) id: TaskIdentity,
    pub(crate) code: i32,
    pub(crate) lifecycle: LifecycleReport,
}

struct TaskRecord<R> {
    // Drop actual backing before the execution cleanup fence on abort.
    resources: Option<R>,
    parent: Option<TaskIdentity>,
    execution: PrivateExecution,
    wait: Option<u64>,
    exit_pending: Option<i32>,
    exit: Option<TaskExit>,
}

/// Exclusive BSP owner. Registry membership owns actual detached user
/// resources, not just a fixture slot index. A selection identifies the
/// exact admission and its resource-bearing record; task IDs survive
/// queue/wait generations but never survive a consumed terminal result.
pub(crate) struct SwitchSession<R> {
    tasks: BoundedRegistry<TaskRecord<R>, LIMIT>,
    selected: Option<TaskIdentity>,
    // Drop task resources/cleanup fences before releasing the CPU gate.
    gate: CpuGate,
}
impl<R> SwitchSession<R> {
    pub(crate) fn acquire() -> Option<Self> {
        Some(Self {
            tasks: BoundedRegistry::new(&IDENTITIES),
            selected: None,
            gate: CpuGate::acquire()?,
        })
    }

    pub(crate) fn scope(&mut self) -> SwitchScope<'_, R> {
        assert!(self.selected.is_none() && self.tasks.is_empty());
        SwitchScope(self)
    }
}

pub(crate) struct SwitchScope<'a, R>(&'a mut SwitchSession<R>);
impl<R> SwitchScope<'_, R> {
    /// Move validated actual resources into a new kernel-owned record. A
    /// failed bounded insertion cannot publish a runnable owner. Caller
    /// explicitly publishes readiness after its admission checks.
    pub(crate) fn prepare(&mut self, resources: R) -> Option<TaskIdentity> {
        self.prepare_record(None, resources)
    }

    /// The trusted private loader explicitly admits a bounded child of an
    /// already-owned live parent. No guest Spawn or global process tree.
    pub(crate) fn prepare_child(
        &mut self,
        parent: TaskIdentity,
        resources: R,
    ) -> Option<TaskIdentity> {
        let r = self.0.tasks.get(parent)?;
        if self.0.selected.is_some()
            || !matches!(r.execution.state, TaskState::Prepared | TaskState::Ready)
            || r.execution.fence.busy()
            || r.resources.is_none()
        {
            return None;
        }
        self.prepare_record(Some(parent), resources)
    }

    fn prepare_record(
        &mut self,
        parent: Option<TaskIdentity>,
        resources: R,
    ) -> Option<TaskIdentity> {
        if self.0.selected.is_some() {
            return None;
        }
        let id = self
            .0
            .tasks
            .insert(TaskRecord {
                resources: Some(resources),
                parent,
                execution: PrivateExecution::new(self.0.gate.cpu, None),
                wait: None,
                exit_pending: None,
                exit: None,
            })
            .ok()?;
        self.0.tasks.get_mut(id)?.execution.state = TaskState::Prepared;
        Some(id)
    }

    pub(crate) fn publish_prepared(&mut self, id: TaskIdentity) -> Option<()> {
        if self.0.selected.is_some() {
            return None;
        }
        let r = self.0.tasks.get_mut(id)?;
        if r.execution.state != TaskState::Prepared
            || r.resources.is_none()
            || r.execution.fence.busy()
        {
            return None;
        }
        r.execution.state = r.execution.state.make_ready()?;
        Some(())
    }

    pub(crate) fn ready(&self, id: TaskIdentity) -> bool {
        self.0.selected.is_none()
            && self.0.tasks.get(id).is_some_and(|r| {
                r.execution.state == TaskState::Ready
                    && !r.execution.fence.busy()
                    && r.resources.is_some()
                    && r.wait.is_none()
                    && r.exit.is_none()
            })
    }

    /// Safe read-only inspection of a ready/prepared or blocked record in
    /// the boot root. No selected hardware owner (even Returned) can be
    /// bypassed by a second mutable resource binding.
    pub(crate) fn resources(&self, id: TaskIdentity) -> Option<&R> {
        if self.0.selected.is_some() {
            return None;
        }
        self.0.tasks.get(id)?.resources.as_ref()
    }

    /// Architecture entry gets the exact resource owner together with its
    /// private fence. No caller-supplied raw root or foreign frame.
    pub(super) fn entry_owner(
        &mut self,
        id: TaskIdentity,
    ) -> Option<(&mut PrivateExecution, &mut R)> {
        if !self.ready(id)
            || self
                .0
                .tasks
                .iter()
                .any(|(_, r)| r.execution.fence.entered())
        {
            return None;
        }
        self.0.selected = Some(id);
        let r = self.0.tasks.get_mut(id)?;
        Some((&mut r.execution, r.resources.as_mut()?))
    }

    /// Identity of the actual live owner returned by HAL, not a caller
    /// provided number, queue observation or arbitrary registry lookup.
    /// The private native GetPid service uses this only on a validated SVC.
    pub(crate) fn returned_identity(&self) -> Option<TaskIdentity> {
        let id = self.0.selected?;
        let r = self.0.tasks.get(id)?;
        (r.execution.state == TaskState::Running
            && r.execution.returned.is_some()
            && !r.execution.fence.finalizing()
            && r.resources.is_some())
        .then_some(id)
    }

    /// Trusted handling of the actual selected Returned trap only.
    pub(crate) fn returned_resources_mut(&mut self, id: TaskIdentity) -> Option<&mut R> {
        if self.0.selected != Some(id) {
            return None;
        }
        let r = self.0.tasks.get_mut(id)?;
        if r.execution.state != TaskState::Running || r.execution.returned.is_none() {
            return None;
        }
        r.resources.as_mut()
    }

    pub(crate) fn publish_ready(&mut self, id: TaskIdentity) -> Option<()> {
        if self.0.selected != Some(id) {
            return None;
        }
        let r = self.0.tasks.get_mut(id)?;
        if r.execution.returned.is_none() || r.execution.state != TaskState::Running {
            return None;
        }
        r.execution.resume_ready()?;
        self.0.selected = None;
        Some(())
    }

    /// Registered wait identity is independent of task identity and
    /// runnable observations. A stale completion cannot enter a fresh task.
    pub(crate) fn publish_blocked(&mut self, id: TaskIdentity, generation: u64) -> Option<()> {
        if self.0.selected != Some(id)
            || self.0.tasks.iter().any(|(_, r)| r.wait == Some(generation))
        {
            return None;
        }
        let r = self.0.tasks.get_mut(id)?;
        r.execution.suspend_returned(true)?;
        r.wait = Some(generation);
        self.0.selected = None;
        Some(())
    }

    pub(crate) fn blocked(&self, id: TaskIdentity, generation: u64) -> bool {
        self.0.tasks.get(id).is_some_and(|r| {
            r.wait == Some(generation)
                && r.execution.state == TaskState::Blocked
                && !r.execution.fence.busy()
        })
    }

    /// Only the exact consumed wait owner may update a blocked context;
    /// successful return is written before making it selectable.
    pub(crate) fn blocked_resources_mut(
        &mut self,
        id: TaskIdentity,
        generation: u64,
    ) -> Option<&mut R> {
        if self.0.selected.is_some() || !self.blocked(id, generation) {
            return None;
        }
        self.0.tasks.get_mut(id)?.resources.as_mut()
    }

    pub(crate) fn wake(&mut self, id: TaskIdentity, generation: u64) -> Option<()> {
        if self.0.selected.is_some() || !self.blocked(id, generation) {
            return None;
        }
        let r = self.0.tasks.get_mut(id)?;
        r.execution.assert_cpu();
        if r.execution.returned.is_some() || r.resources.is_none() {
            return None;
        }
        r.execution.state = r.execution.state.wake()?;
        r.wait = None;
        Some(())
    }

    /// Terminal trap is still fenced. The exit code stays private until
    /// the actual registered backing is destroyed and finalization retires.
    pub(crate) fn close_selected(&mut self, id: TaskIdentity, code: i32) -> Option<()> {
        if self.0.selected != Some(id) || self.0.tasks.iter().any(|(_, r)| r.parent == Some(id)) {
            return None;
        }
        let r = self.0.tasks.get_mut(id)?;
        if r.execution.returned.is_none() || r.execution.state != TaskState::Running {
            return None;
        }
        r.execution.close();
        r.exit_pending = Some(code);
        Some(())
    }

    /// Trusted post-terminal cleanup of the exact selected owner, still
    /// fenced against hardware admission and exit publication. Capture
    /// reads/close may touch real private descriptor backends here; the
    /// registry itself still owns and ultimately drops all backing.
    pub(crate) fn retiring_resources_mut(&mut self, id: TaskIdentity) -> Option<&mut R> {
        if self.0.selected != Some(id) {
            return None;
        }
        let r = self.0.tasks.get_mut(id)?;
        if r.execution.state != TaskState::Dead
            || !r.execution.fence.finalizing()
            || r.exit_pending.is_none()
            || r.exit.is_some()
        {
            return None;
        }
        r.resources.as_mut()
    }

    /// Registry, not a caller's assertion, performs resource retirement.
    /// Drop backing before releasing the cleanup fence and publishing exit.
    pub(crate) fn finish_retirement(&mut self, id: TaskIdentity) -> Option<TaskExit> {
        if self.0.selected != Some(id) {
            return None;
        }
        let r = self.0.tasks.get_mut(id)?;
        if !r.execution.fence.finalizing() || r.execution.state != TaskState::Dead {
            return None;
        }
        let code = r.exit_pending.take()?;
        drop(r.resources.take()?);
        let lifecycle = r.execution.finish_cleanup()?;
        let report = TaskExit {
            id,
            code,
            lifecycle,
        };
        r.exit = Some(report);
        self.0.selected = None;
        Some(report)
    }

    /// Only the private session scope has result authority; it is not a
    /// user-facing Wait ABI. No result while admission is closed but
    /// backing remains owned. Snapshot is non-consuming.
    pub(crate) fn exit_snapshot(&self, id: TaskIdentity) -> Option<TaskExit> {
        let r = self.0.tasks.get(id)?;
        if r.execution.state != TaskState::Reaped
            || r.execution.fence.busy()
            || r.resources.is_some()
        {
            return None;
        }
        r.exit
    }

    /// Native nonblocking WaitProcess in a real selected Returned parent.
    /// No arbitrary parent ID from the caller: the selected owner's identity
    /// is the authority. Only the matching live child membership counts.
    pub(crate) fn child_exit_for_current(
        &self,
        requested: u32,
    ) -> Result<TaskExit, crate::native_wait_status::ChildWaitError> {
        use crate::native_wait_status::{select_ready, ChildWaitError};
        let parent = self.returned_identity().ok_or(ChildWaitError::NoChild)?;
        let matching = self
            .0
            .tasks
            .iter()
            .filter(|(id, r)| {
                r.parent == Some(parent) && (requested == 0 || id.raw() == u64::from(requested))
            })
            .map(|(id, _)| (id, self.exit_snapshot(id).is_some()));
        let id = select_ready(matching)?;
        self.exit_snapshot(id).ok_or(ChildWaitError::NotReady)
    }

    /// Consume exactly the prior terminal observation after a successful
    /// checked status copy to the selected parent's own root. BSP private
    /// scope has no concurrent registry mutation between those steps; the
    /// child membership and complete report are still revalidated.
    pub(crate) fn consume_child_exit_for_current(
        &mut self,
        expected: TaskExit,
    ) -> Option<TaskExit> {
        let parent = self.returned_identity()?;
        let r = self.0.tasks.get(expected.id)?;
        if r.parent != Some(parent) || self.exit_snapshot(expected.id) != Some(expected) {
            return None;
        }
        drop(self.0.tasks.remove(expected.id)?);
        Some(expected)
    }

    /// Consume the exact terminal record once. The empty slot may be
    /// reused, but the stale ID remains invalid even in a later session.
    pub(crate) fn consume_exit(&mut self, id: TaskIdentity) -> Option<TaskExit> {
        if self.0.selected.is_some() || self.0.tasks.get(id)?.parent.is_some() {
            return None;
        }
        let exit = self.exit_snapshot(id)?;
        drop(self.0.tasks.remove(id)?);
        Some(exit)
    }

    pub(crate) fn retired(&self) -> bool {
        self.0.selected.is_none() && self.0.tasks.is_empty()
    }
}

impl<R> Drop for SwitchScope<'_, R> {
    fn drop(&mut self) {
        for (_, r) in self.0.tasks.iter_mut() {
            if !matches!(r.execution.state, TaskState::Dead | TaskState::Reaped) {
                r.execution.close();
            }
        }
        // On failure the actual backing destructor runs before its
        // per-task fence, then the session releases the CPU gate. The
        // caller's clockevent owner must be retired before session drop.
    }
}
