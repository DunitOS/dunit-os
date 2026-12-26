//! Bounded Sleep for the actual private registered static-app owner. The
//! real hardware watchdog retires on SVC return; the shared private deadline
//! owner now blocks, acknowledges a timer in its actual boot root and wakes
//! the exact saved frame. No ARM scheduler or public Process policy.
use super::{RegisteredApp, registered_deadline::{BlockOutcome, DeadlineState, DispatchOutcome, Plan, MAX_BLOCK_NS}};
use crate::{arch::vectors::SwitchScope, clock::{arm_wait, Deadline}, native_call::numbers::EINVAL, task_identity::TaskIdentity};
use core::fmt::Write;

const MAX_SLEEP_MS: u64 = MAX_BLOCK_NS / 1_000_000;

pub(super) struct SleepState {
    zero: u32,
    rejected: u32,
    waits: u32,
    wakes: u32,
    irqs: u32,
}
impl SleepState {
    pub(super) const fn new() -> Self {
        Self { zero: 0, rejected: 0, waits: 0, wakes: 0, irqs: 0 }
    }
    fn reject(&mut self, error: i64) -> Option<DispatchOutcome> {
        self.rejected = self.rejected.checked_add(1)?;
        Some(DispatchOutcome::Immediate(error))
    }
    pub(super) fn run<'a>(
        &mut self,
        deadlines: &mut DeadlineState,
        execution: &mut SwitchScope<'_, RegisteredApp<'a>>,
        id: TaskIdentity,
        root: usize,
        ms: u64,
        overall: Deadline,
        uart: &mut impl Write,
    ) -> Option<DispatchOutcome> {
        if execution.returned_identity() != Some(id)
            || !execution.returned_resources_mut(id)?.valid_context(root)
            || arm_wait::active()
        { return None; }
        if ms == 0 {
            self.zero = self.zero.checked_add(1)?;
            return Some(DispatchOutcome::Immediate(0));
        }
        if ms > MAX_SLEEP_MS { return self.reject(EINVAL); }
        let duration = ms.checked_mul(1_000_000)?;
        match deadlines.block(execution, id, root, Plan::Relative(duration), overall,
            |block| {
                self.waits = self.waits.checked_add(1)?;
                writeln!(uart,
                    "[ARM-APP-SLEEP] blocked id={} generation={} timer_generation={} requested_ms={} start={} due={}",
                    id.raw(), block.generation, block.timer_generation, ms, block.start, block.deadline).ok()
            }, |_, _| Some(0))? {
            BlockOutcome::DueBeforeBlock => None, // positive relative Sleep cannot synthesize a wake
            BlockOutcome::Rejected(error) => self.reject(error),
            BlockOutcome::Woken(wake) => {
                if wake.result != 0 { return None; }
                self.wakes = self.wakes.checked_add(1)?;
                self.irqs = self.irqs.checked_add(wake.irqs)?;
                writeln!(uart,
                    "[ARM-APP-SLEEP] woke id={} generation={} timer_generation={} observed={} elapsed_ns={}; actual GIC ACK/EOI, stale/duplicate wake rejected",
                    id.raw(), wake.block.generation, wake.block.timer_generation, wake.observed,
                    wake.observed.checked_sub(wake.block.start)?).ok()?;
                Some(DispatchOutcome::Woken)
            }
        }
    }
    pub(super) fn report(&self, id: TaskIdentity, uart: &mut impl Write) -> Option<()> {
        if self.waits != self.wakes || self.waits != self.irqs || arm_wait::active() { return None; }
        if self.waits != 0 || self.zero != 0 || self.rejected != 0 {
            writeln!(uart,
                "[ARM-APP-SLEEP-SUMMARY] id={} zero={} blocked={} wakes={} rejected={} IRQs={}; actual owner transitions, no scheduler",
                id.raw(), self.zero, self.waits, self.wakes, self.rejected, self.irqs).ok()?;
        }
        Some(())
    }
}
