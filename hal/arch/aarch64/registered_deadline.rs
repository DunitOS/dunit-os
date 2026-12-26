//! One bounded private registered owner deadline. The caller has dropped
//! its EL0 entry watchdog and owns a validated Returned context. Timer
//! registry generations are local to each exclusive hardware session;
//! lifecycle generations persist across the owner's different syscall types.
use super::RegisteredApp;
use crate::{
    arch::vectors::SwitchScope,
    bootstrap::early_irq::WaitTimer,
    clock::{self, arm_wait::{self, Admission, Wait}, Deadline},
    native_call::numbers::{EAGAIN, EINVAL, EOPNOTSUPP},
    task_context::UserControlContext,
    task_identity::TaskIdentity,
};

pub(super) const MAX_BLOCK_NS: u64 = 500_000_000;

#[derive(Clone, Copy)]
pub(super) enum Plan {
    Relative(u64),
    Absolute(u64),
}
impl Plan {
    fn due(self, now: u64, overall: Deadline) -> Result<Option<u64>, i64> {
        let due = match self {
            Self::Relative(duration) => now.checked_add(duration).ok_or(EINVAL)?,
            Self::Absolute(deadline) if deadline <= now => return Ok(None),
            Self::Absolute(deadline) => deadline,
        };
        if due == u64::MAX || due.checked_sub(now).ok_or(EINVAL)? > MAX_BLOCK_NS {
            return Err(EOPNOTSUPP);
        }
        if due >= overall.at_ns() { return Err(EAGAIN); }
        Ok(Some(due))
    }
}

/// The exact temporary timer registration and distinct owner wait identity.
#[derive(Clone, Copy)]
pub(super) struct BlockInfo {
    pub(super) start: u64,
    pub(super) deadline: u64,
    pub(super) generation: u64,
    pub(super) timer_generation: u64,
}
pub(super) struct WakeWitness {
    pub(super) block: BlockInfo,
    pub(super) observed: u64,
    pub(super) irqs: u32,
    pub(super) result: i64,
}
pub(super) enum BlockOutcome {
    DueBeforeBlock,
    Rejected(i64),
    Woken(WakeWitness),
}
pub(super) enum DispatchOutcome {
    Immediate(i64),
    Woken,
}

pub(super) struct DeadlineState {
    last_generation: Option<u64>,
}
impl DeadlineState {
    pub(super) const fn new() -> Self { Self { last_generation: None } }

    pub(super) fn block<'a>(
        &mut self,
        execution: &mut SwitchScope<'_, RegisteredApp<'a>>,
        id: TaskIdentity,
        root: usize,
        plan: Plan,
        overall: Deadline,
        on_block: impl FnOnce(BlockInfo) -> Option<()>,
        complete: impl FnOnce(&mut RegisteredApp<'a>, u64) -> Option<i64>,
    ) -> Option<BlockOutcome> {
        if execution.returned_identity() != Some(id)
            || !execution.returned_resources_mut(id)?.valid_context(root)
            || arm_wait::active()
        {
            return None;
        }
        match plan.due(clock::monotonic_ns(), overall) {
            Ok(Some(_)) => {},
            Ok(None) => return Some(BlockOutcome::DueBeforeBlock),
            Err(error) => return Some(BlockOutcome::Rejected(error)),
        }
        let timer = WaitTimer::begin()?;
        let mut admitted = None;
        for _ in 0..3 {
            let start = clock::monotonic_ns();
            let deadline = match plan.due(start, overall) {
                Ok(Some(deadline)) => deadline,
                Ok(None) => return Some(BlockOutcome::DueBeforeBlock),
                Err(error) => return Some(BlockOutcome::Rejected(error)),
            };
            match arm_wait::register(Wait { token: id.raw(), deadline_ns: deadline }, arm_wait::checkpoint()?)? {
                Admission::Registered(generation) => { admitted = Some((start, deadline, generation)); break; }
                // Relative Sleep retries a fresh complete interval; an
                // absolute wait never extends its original user deadline.
                Admission::Retry => continue,
                Admission::Full => return Some(BlockOutcome::Rejected(EAGAIN)),
            }
        }
        let Some((start, deadline, timer_generation)) = admitted else {
            return Some(BlockOutcome::Rejected(EAGAIN));
        };
        let generation = match self.last_generation {
            Some(previous) => previous.checked_add(1)?,
            None => 1,
        };
        let block = BlockInfo { start, deadline, generation, timer_generation };
        let saved = execution.returned_resources_mut(id)?.frame.location();
        execution.publish_blocked(id, generation)?;
        if !execution.blocked(id, generation) || execution.ready(id) || execution.returned_identity().is_some() {
            return None;
        }
        // A previous Sleep, WaitSet or Poll wait cannot resolve this new task
        // generation even if the temporary hardware registry reused zero.
        if let Some(previous) = self.last_generation {
            if execution.wake(id, previous).is_some() || execution.blocked_resources_mut(id, previous).is_some() {
                return None;
            }
        }
        on_block(block)?;
        timer.wait_irq_bounded(overall)?;
        let event = arm_wait::take_ready()?;
        let observed = clock::monotonic_ns();
        if event.entry.token != id.raw() || event.generation != timer_generation
            || event.entry.deadline_ns != deadline || observed < deadline
            || arm_wait::take_ready().is_some() || arm_wait::cancel(timer_generation)?
            || !execution.blocked(id, generation) || execution.ready(id)
        {
            return None;
        }
        let irqs = timer.finish()?;
        if irqs != 1 || arm_wait::active() || overall.expired() { return None; }
        let app = execution.blocked_resources_mut(id, generation)?;
        if !app.valid_context(root) || app.frame.location() != saved { return None; }
        // Service-specific actual result and any checked user copy complete
        // before making this owner selectable; no aliasing ready context.
        let result = complete(app, observed)?;
        app.frame.set_result_bits(result as u64);
        execution.wake(id, generation)?;
        if !execution.ready(id) || execution.wake(id, generation).is_some() { return None; }
        self.last_generation = Some(generation);
        Some(BlockOutcome::Woken(WakeWitness { block, observed, irqs, result }))
    }
}
