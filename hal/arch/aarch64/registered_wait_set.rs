//! Existing call-scoped native WaitSet for an actual private registered
//! static app. Admit only its own redirected/granted regular descriptors and
//! elapsed monotonic TIMER interests. No global process/IPC/epoll objects or
//! other asynchronous readiness providers are installed in this profile.
use super::{RegisteredApp, Streams, UserAddressSpace, MAX_CAPTURE, USER_START,
    registered_deadline::{BlockOutcome, DeadlineState, DispatchOutcome, Plan}};
use crate::{
    arch::vectors::SwitchScope,
    clock::{self, arm_wait, Deadline},
    descriptor_slots::DescriptorBinding,
    fs::vfs::{FileSystem, FileType},
    native_call::numbers::{EBADF, EFAULT, ENOMEM, EOPNOTSUPP},
    native_wait_set::{self, Evaluation, Request, Snapshot},
    task_identity::TaskIdentity,
    user_vm::UserBounds,
};
use alloc::vec::Vec;
use core::fmt::Write;
use dunit_wait_abi::{Interest, DESCRIPTOR, ERROR, HANGUP, READ, TIMER, WRITE};

fn writable(space: &UserAddressSpace<'_>, output: u64, len: usize) -> Result<(), i64> {
    if len == 0 { return Ok(()); }
    let span = UserBounds::new(USER_START).span(usize::try_from(output).map_err(|_| EFAULT)?, len).ok_or(EFAULT)?;
    if span.pages().any(|page| space.page(page).map(|p| p.1) != Some(super::UserAccess::ReadWrite)) {
        return Err(EFAULT);
    }
    Ok(())
}

fn binding(streams: &Streams, interest: &Interest) -> Result<u64, i64> {
    match interest.kind {
        DESCRIPTOR => streams.slots.get(&(interest.object as u32)).map(DescriptorBinding::binding).ok_or(EBADF),
        TIMER => Ok(0),
        _ => Err(EOPNOTSUPP), // no private global Process/IPC authority
    }
}

fn readiness(streams: &mut Streams, interest: &Interest, identity: u64) -> (u32, u64) {
    let fd = interest.object as u32;
    if streams.slots.get_matching(fd, identity).is_none() {
        return (HANGUP | ERROR, 0);
    }
    // These are actual pinned regular file descriptions. Read at EOF is
    // still nonblocking READ readiness, never consume or move their offset.
    if let Some(file) = streams.input(u64::from(fd)) {
        let ready = match file.stat() {
            Ok(stat) if stat.file_type == FileType::File => interest.interest & READ,
            _ => ERROR,
        };
        return (ready, 0);
    }
    // Redirected writable output is an actual private unmounted MemFS
    // handle, not terminal readiness or a synthetic socket/pipe source.
    let ready = match streams.writer(u64::from(fd)).and_then(|handle| streams.capture.stat_handle(handle).ok()) {
        Some(stat) if stat.file_type == FileType::File && stat.size < MAX_CAPTURE => interest.interest & WRITE,
        Some(stat) if stat.file_type == FileType::File => if interest.interest & WRITE != 0 { ERROR } else { 0 },
        _ => ERROR,
    };
    (ready, 0)
}

struct Pending {
    snapshot: Snapshot,
    output: u64,
    deadline: u64,
}
impl Pending {
    fn begin(app: &RegisteredApp<'_>, args: [u64; 6]) -> Result<Self, i64> {
        let request = Request::validate(args[1] as usize, args[3] as usize, args[5])?;
        writable(&app.space, args[2], request.output_len())?;
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(request.input_len()).map_err(|_| ENOMEM)?;
        bytes.resize(request.input_len(), 0);
        if !bytes.is_empty() {
            app.space.copy_from_user(args[0] as usize, &mut bytes).ok_or(EFAULT)?;
        }
        let snapshot = request.snapshot(&bytes, |interest| binding(&app.streams, interest))?;
        Ok(Self { snapshot, output: args[2], deadline: native_wait_set::deadline(clock::monotonic_ns(), args[4]) })
    }
    fn evaluate(&self, app: &mut RegisteredApp<'_>, now: u64) -> Result<Evaluation, i64> {
        writable(&app.space, self.output, self.snapshot.output_len())?;
        self.snapshot.evaluate(now, self.deadline, |interest, identity| readiness(&mut app.streams, interest, identity))
    }
    fn copy_result(&self, app: &mut RegisteredApp<'_>, bytes: &[u8]) -> i64 {
        if !bytes.is_empty() && app.space.copy_to_user(self.output as usize, bytes).is_none() {
            EFAULT
        } else { (bytes.len() / 24) as i64 }
    }
}

pub(super) struct WaitSetState {
    immediate: u32,
    rejected: u32,
    blocked: u32,
    wakes: u32,
    irqs: u32,
}
impl WaitSetState {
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
        args: [u64;6],
        overall: Deadline,
        uart: &mut impl Write,
    ) -> Option<DispatchOutcome> {
        if execution.returned_identity() != Some(id)
            || !execution.returned_resources_mut(id)?.valid_context(root)
            || arm_wait::active()
        { return None; }
        let pending = match Pending::begin(execution.returned_resources_mut(id)?, args) {
            Ok(pending) => pending,
            Err(error) => return self.reject(error),
        };
        // If a valid absolute deadline passed during timer setup, recheck
        // the immutable owned snapshot, not an expired/synthetic hardware
        // registration. This is immediate level readiness, never a wake.
        for _ in 0..3 {
            let app = execution.returned_resources_mut(id)?;
            let evaluate = match pending.evaluate(app, clock::monotonic_ns()) {
                Ok(value) => value,
                Err(error) => return self.reject(error),
            };
            match evaluate {
                Evaluation::Ready(bytes) => {
                    let result = pending.copy_result(app, &bytes);
                    if result < 0 { return self.reject(result); }
                    self.immediate = self.immediate.checked_add(1)?;
                    return Some(DispatchOutcome::Immediate(result));
                }
                Evaluation::Wait(deadline) => {
                    match deadlines.block(execution, id, root, Plan::Absolute(deadline), overall,
                        |block| {
                            self.blocked = self.blocked.checked_add(1)?;
                            writeln!(uart,
                                "[ARM-APP-WAITSET] blocked id={} generation={} timer_generation={} start={} due={}",
                                id.raw(), block.generation, block.timer_generation, block.start, block.deadline).ok()
                        }, |app, now| {
                            // Same owner, same exact descriptor binding and
                            // original absolute timer/timeout. Output preflight
                            // and checked copy happen before Ready publication.
                            match pending.evaluate(app, now) {
                                Ok(Evaluation::Ready(bytes)) => Some(pending.copy_result(app, &bytes)),
                                Err(error) => Some(error),
                                Ok(Evaluation::Wait(_)) => None, // actual consumed IRQ must be due
                            }
                        })? {
                        BlockOutcome::DueBeforeBlock => continue,
                        BlockOutcome::Rejected(error) => return self.reject(error),
                        BlockOutcome::Woken(wake) => {
                            self.wakes = self.wakes.checked_add(1)?;
                            self.irqs = self.irqs.checked_add(wake.irqs)?;
                            writeln!(uart,
                                "[ARM-APP-WAITSET] woke id={} generation={} timer_generation={} observed={} elapsed_ns={} result={}; exact snapshot checked result/copy before Ready, actual GIC ACK/EOI",
                                id.raw(), wake.block.generation, wake.block.timer_generation, wake.observed,
                                wake.observed.checked_sub(wake.block.start)?, wake.result).ok()?;
                            return Some(DispatchOutcome::Woken);
                        }
                    }
                }
            }
        }
        None
    }
    pub(super) fn report(&self, id: TaskIdentity, uart: &mut impl Write) -> Option<()> {
        if self.blocked != self.wakes || self.blocked != self.irqs || arm_wait::active() { return None; }
        if self.immediate != 0 || self.rejected != 0 || self.blocked != 0 {
            writeln!(uart,
                "[ARM-APP-WAITSET-SUMMARY] id={} immediate={} blocked={} wakes={} rejected={} IRQs={}; private local descriptors/timer, no Process",
                id.raw(), self.immediate, self.blocked, self.wakes, self.rejected, self.irqs).ok()?;
        }
        Some(())
    }
}
