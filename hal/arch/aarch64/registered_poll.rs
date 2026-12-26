//! Existing native Poll for the actual private registered static owner.
//! Exact in/out record snapshot and immutable local slot generations; no
//! generic Process, persistent WaitSet, IPC, pipe/socket or ambient PTY.
use super::{RegisteredApp, registered_readiness,
    registered_deadline::{BlockOutcome, DeadlineState, DispatchOutcome, Plan}};
use crate::{
    arch::vectors::SwitchScope,
    clock::{self, arm_wait, Deadline},
    native_call::numbers::{EFAULT, ENOMEM},
    native_poll::{self, POLL_INVALID, Request, Rows},
    task_identity::TaskIdentity,
};
use alloc::vec::Vec;
use core::fmt::Write;

// Both native wire formats share the four low readiness bits, but bit 16
// is INVALID for Poll and ELAPSED for WaitSet. Encode it only in Poll.
const _: () = assert!(native_poll::POLL_READ as u32 == dunit_wait_abi::READ
    && native_poll::POLL_WRITE as u32 == dunit_wait_abi::WRITE
    && native_poll::POLL_HUP as u32 == dunit_wait_abi::HANGUP
    && native_poll::POLL_ERROR as u32 == dunit_wait_abi::ERROR);

struct Pending {
    rows: Rows,
    bindings: Vec<Option<u64>>,
    output: u64,
    deadline: u64,
}
impl Pending {
    fn begin(app: &RegisteredApp<'_>, args: [u64; 6]) -> Result<Self, i64> {
        let request = Request::validate(args[1] as usize)?;
        registered_readiness::writable(&app.space, args[0], request.length())?;
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(request.length()).map_err(|_| ENOMEM)?;
        bytes.resize(request.length(), 0);
        if !bytes.is_empty() {
            app.space.copy_from_user(args[0] as usize, &mut bytes).ok_or(EFAULT)?;
        }
        // Validate the entire in/out array before binding *any* object.
        let rows = Rows::validate(request, bytes)?;
        let mut bindings = Vec::new();
        bindings.try_reserve_exact(rows.len()).map_err(|_| ENOMEM)?;
        for fd in rows.descriptors() {
            bindings.push(if fd < 0 { None } else { registered_readiness::binding(&app.streams, fd as u32) });
        }
        Ok(Self { rows, bindings, output: args[0], deadline: args[2] })
    }

    fn evaluate(&mut self, app: &mut RegisteredApp<'_>, now: impl FnOnce() -> u64) -> Result<Option<usize>, i64> {
        registered_readiness::writable(&app.space, self.output, self.rows.bytes().len())?;
        let bindings = &self.bindings;
        let ready = self.rows.evaluate(|index, fd, requested| {
            // Negative rows never invoke this callback. Missing or stale
            // nonnegative bindings get a per-row INVALID, not global lookup.
            bindings[index].and_then(|identity| registered_readiness::ready(&mut app.streams, fd, requested as u32, identity))
                .map(|mask| mask as u16).unwrap_or(POLL_INVALID)
        });
        if native_poll::complete(ready, self.deadline, now) { Ok(Some(ready)) } else { Ok(None) }
    }

    fn copy_result(&self, app: &mut RegisteredApp<'_>, ready: usize) -> i64 {
        let bytes = self.rows.bytes();
        if !bytes.is_empty() && app.space.copy_to_user(self.output as usize, bytes).is_none() {
            EFAULT
        } else { ready as i64 }
    }
}

pub(super) struct PollState {
    immediate: u32,
    rejected: u32,
    blocked: u32,
    wakes: u32,
    irqs: u32,
}
impl PollState {
    pub(super) const fn new() -> Self {
        Self { immediate: 0, rejected: 0, blocked: 0, wakes: 0, irqs: 0 }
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
        args: [u64; 6],
        overall: Deadline,
        uart: &mut impl Write,
    ) -> Option<DispatchOutcome> {
        if execution.returned_identity() != Some(id)
            || !execution.returned_resources_mut(id)?.valid_context(root)
            || arm_wait::active()
        { return None; }
        let mut pending = match Pending::begin(execution.returned_resources_mut(id)?, args) {
            Ok(pending) => pending,
            Err(error) => return self.reject(error),
        };
        for _ in 0..3 {
            let app = execution.returned_resources_mut(id)?;
            match pending.evaluate(app, clock::monotonic_ns) {
                Ok(Some(ready)) => {
                    let result = pending.copy_result(app, ready);
                    if result < 0 { return self.reject(result); }
                    self.immediate = self.immediate.checked_add(1)?;
                    return Some(DispatchOutcome::Immediate(result));
                }
                Err(error) => return self.reject(error),
                Ok(None) => {},
            }
            // No current readiness. Only the original finite absolute poll
            // deadline can wake this private owner (same shared deadline
            // generation as Sleep/WaitSet); no synthetic producer callback.
            match deadlines.block(execution, id, root, Plan::Absolute(pending.deadline), overall,
                |block| {
                    self.blocked = self.blocked.checked_add(1)?;
                    writeln!(uart,
                        "[ARM-APP-POLL] blocked id={} generation={} timer_generation={} start={} due={}",
                        id.raw(), block.generation, block.timer_generation, block.start, block.deadline).ok()
                }, |app, now| {
                    match pending.evaluate(app, || now) {
                        Ok(Some(ready)) => Some(pending.copy_result(app, ready)),
                        Err(error) => Some(error),
                        Ok(None) => None, // consumed timer must be due
                    }
                })? {
                BlockOutcome::DueBeforeBlock => continue,
                BlockOutcome::Rejected(error) => return self.reject(error),
                BlockOutcome::Woken(wake) => {
                    self.wakes = self.wakes.checked_add(1)?;
                    self.irqs = self.irqs.checked_add(wake.irqs)?;
                    writeln!(uart,
                        "[ARM-APP-POLL] woke id={} generation={} timer_generation={} observed={} elapsed_ns={} result={}; exact array checked copy before Ready, actual GIC ACK/EOI",
                        id.raw(), wake.block.generation, wake.block.timer_generation, wake.observed,
                        wake.observed.checked_sub(wake.block.start)?, wake.result).ok()?;
                    return Some(DispatchOutcome::Woken);
                }
            }
        }
        None
    }
    pub(super) fn report(&self, id: TaskIdentity, uart: &mut impl Write) -> Option<()> {
        if self.blocked != self.wakes || self.blocked != self.irqs || arm_wait::active() { return None; }
        if self.immediate != 0 || self.rejected != 0 || self.blocked != 0 {
            writeln!(uart,
                "[ARM-APP-POLL-SUMMARY] id={} immediate={} blocked={} wakes={} rejected={} IRQs={}; exact local descriptor array, no Process",
                id.raw(), self.immediate, self.blocked, self.wakes, self.rejected, self.irqs).ok()?;
        }
        Some(())
    }
}
