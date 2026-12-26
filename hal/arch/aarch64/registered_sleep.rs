//! Bounded Sleep for the actual private registered static-app owner. The
//! real hardware watchdog has already retired on SVC return; the single
//! boot CPU now owns a temporary deadline registry and acknowledges an IRQ
//! in its kernel root. This is not an ARM scheduler or public Process API.
use super::RegisteredApp;
use crate::{
    arch::vectors::SwitchScope,
    bootstrap::early_irq::WaitTimer,
    clock::{
        self,
        arm_wait::{self, Admission, Wait},
        Deadline,
    },
    native_call::numbers::{EAGAIN, EINVAL},
    task_context::UserControlContext,
    task_identity::TaskIdentity,
};
use core::fmt::Write;

// Same finite explicit admission policy as the separate native pair proof.
// The existing idle IRQ witness has a 1s independent hardware-failure cap.
const MAX_SLEEP_MS: u64 = 500;

pub(super) enum Outcome {
    Immediate(i64),
    Woken,
}

pub(super) struct SleepState {
    zero: u32,
    rejected: u32,
    waits: u32,
    wakes: u32,
    irqs: u32,
    // Each temporary hardware registry starts its own generation sequence.
    // Task wait identities must NOT alias earlier waits of this same owner.
    last_generation: Option<u64>,
}

impl SleepState {
    pub(super) const fn new() -> Self {
        Self {
            zero: 0,
            rejected: 0,
            waits: 0,
            wakes: 0,
            irqs: 0,
            last_generation: None,
        }
    }

    fn reject(&mut self, error: i64) -> Option<Outcome> {
        self.rejected = self.rejected.checked_add(1)?;
        Some(Outcome::Immediate(error))
    }

    pub(super) fn run<'a>(
        &mut self,
        execution: &mut SwitchScope<'_, RegisteredApp<'a>>,
        id: TaskIdentity,
        root: usize,
        ms: u64,
        overall: Deadline,
        uart: &mut impl Write,
    ) -> Option<Outcome> {
        // SVC may only name the exact current returned resource. Raw user
        // arguments cannot select another root, wait token or generation.
        if execution.returned_identity() != Some(id)
            || !execution.returned_resources_mut(id)?.valid_context(root)
            || arm_wait::active()
        {
            return None;
        }
        if ms == 0 {
            self.zero = self.zero.checked_add(1)?;
            return Some(Outcome::Immediate(0));
        }
        if ms > MAX_SLEEP_MS {
            return self.reject(EINVAL);
        }
        // The entire job deadline remains live even while no user is
        // running. Do not silently shorten a requested sleep into success.
        let start = clock::monotonic_ns();
        let requested_ns = ms.checked_mul(1_000_000)?;
        if start.checked_add(requested_ns)? >= overall.at_ns() {
            return self.reject(EAGAIN);
        }
        // Watchdog has been dropped by the caller before entering this
        // service. The temporary owner retires on all error paths before
        // any next native entry or the outer registry destroys resources.
        let timer = WaitTimer::begin()?;
        let mut admitted = None;
        for _ in 0..3 {
            let start = clock::monotonic_ns();
            let deadline = start.checked_add(requested_ns)?;
            if deadline >= overall.at_ns() {
                return self.reject(EAGAIN);
            }
            match arm_wait::register(
                Wait { token: id.raw(), deadline_ns: deadline },
                arm_wait::checkpoint()?,
            )? {
                Admission::Registered(generation) => {
                    admitted = Some((start, deadline, generation));
                    break;
                }
                // A tiny deadline may already cross during setup. Retry a
                // fresh full requested interval, never claim an IRQ from
                // elapsed time or return early.
                Admission::Retry => continue,
                Admission::Full => return self.reject(EAGAIN),
            }
        }
        let Some((start, deadline, timer_generation)) = admitted else {
            return self.reject(EAGAIN);
        };
        let generation = match self.last_generation {
            Some(previous) => previous.checked_add(1)?,
            None => 1,
        };
        let saved = execution.returned_resources_mut(id)?.frame.location();
        execution.publish_blocked(id, generation)?;
        if !execution.blocked(id, generation)
            || execution.ready(id)
            || execution.returned_identity().is_some()
        {
            return None;
        }
        if let Some(previous) = self.last_generation {
            if execution.wake(id, previous).is_some()
                || execution.blocked_resources_mut(id, previous).is_some()
            {
                return None;
            }
        }
        self.waits = self.waits.checked_add(1)?;
        writeln!(uart,
            "[ARM-APP-SLEEP] blocked id={} generation={} timer_generation={} requested_ms={} start={} due={}",
            id.raw(), generation, timer_generation, ms, start, deadline).ok()?;

        // No running task and no synthetic scheduler. Existing private
        // boot-root idle witness requires actual validated GIC ACK/EOI.
        timer.wait_irq_bounded(overall)?;
        let event = arm_wait::take_ready()?;
        let observed = clock::monotonic_ns();
        if event.entry.token != id.raw()
            || event.generation != timer_generation
            || event.entry.deadline_ns != deadline
            || observed < deadline
            || arm_wait::take_ready().is_some()
            || arm_wait::cancel(timer_generation)?
            || !execution.blocked(id, generation)
            || execution.ready(id)
        {
            return None;
        }
        let irqs = timer.finish()?;
        if irqs != 1 || arm_wait::active() || overall.expired() {
            return None;
        }
        self.irqs = self.irqs.checked_add(irqs)?;
        let app = execution.blocked_resources_mut(id, generation)?;
        if !app.valid_context(root) || app.frame.location() != saved {
            return None;
        }
        // Only the exact consumed timer event may complete this syscall.
        // No frame may become selectable until x0 is written in its owner.
        app.frame.set_result_bits(0);
        execution.wake(id, generation)?;
        if !execution.ready(id) || execution.wake(id, generation).is_some() {
            return None;
        }
        self.last_generation = Some(generation);
        self.wakes = self.wakes.checked_add(1)?;
        writeln!(uart,
            "[ARM-APP-SLEEP] woke id={} generation={} timer_generation={} observed={} elapsed_ns={}; actual GIC ACK/EOI, stale/duplicate wake rejected",
            id.raw(), generation, timer_generation, observed, observed.checked_sub(start)?).ok()?;
        Some(Outcome::Woken)
    }

    pub(super) fn report(&self, id: TaskIdentity, uart: &mut impl Write) -> Option<()> {
        if self.waits != self.wakes || self.waits != self.irqs || arm_wait::active() {
            return None;
        }
        if self.waits != 0 || self.zero != 0 || self.rejected != 0 {
            writeln!(uart,
                "[ARM-APP-SLEEP-SUMMARY] id={} zero={} blocked={} wakes={} rejected={} IRQs={}; actual owner transitions, no scheduler",
                id.raw(), self.zero, self.waits, self.wakes, self.rejected, self.irqs).ok()?;
        }
        Some(())
    }
}
