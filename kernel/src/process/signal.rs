//! POSIX signals: per-process dispositions, per-thread masks, altstack,
//! pending queues, interruption semantics (EINTR / SA_RESTART), and
//! x86_64 SignalFrame delivery/sigreturn.
use super::*;
use alloc::collections::BTreeMap;

pub const MAX_SIGNAL: usize = 64;
pub const SIGKILL: i32 = 9;
pub const SIGSTOP: i32 = 19;
pub const SIGCHLD: i32 = 17;
pub const SIGCONT: i32 = 18;
pub const SIGURG: i32 = 23;
pub const SIGWINCH: i32 = 28;
pub const SIGILL: i32 = 4;
pub const SIGFPE: i32 = 8;
pub const SIGSEGV: i32 = 11;
pub const SIGBUS: i32 = 7;

pub const SIG_DFL: u64 = 0;
pub const SIG_IGN: u64 = 1;

pub const SIG_BLOCK: i32 = 0;
pub const SIG_UNBLOCK: i32 = 1;
pub const SIG_SETMASK: i32 = 2;

pub const SA_SIGINFO: u64 = 4;
pub const SA_RESTORER: u64 = 0x0400_0000;
pub const SA_ONSTACK: u64 = 0x0800_0000;
pub const SA_RESTART: u64 = 0x1000_0000;
pub const SA_NODEFER: u64 = 0x4000_0000;
pub const SA_RESETHAND: u64 = 0x8000_0000;

pub const SS_ONSTACK: i32 = 1;
pub const SS_DISABLE: i32 = 2;
pub const MINSIGSTKSZ: u64 = 2048;

pub const SI_USER: i32 = 0;
pub const SI_TKILL: i32 = -6;
pub const SI_KERNEL: i32 = 128;
pub const FPE_INTDIV: i32 = 1;
pub const ILL_ILLOPC: i32 = 1;
pub const SEGV_MAPERR: i32 = 1;
pub const SEGV_ACCERR: i32 = 2;
pub const BUS_ADRALN: i32 = 1;

const UNMASKABLE: u64 = (1u64 << (SIGKILL - 1)) | (1u64 << (SIGSTOP - 1));
const SIGFRAME_MAGIC: u64 = 0x4455_4E49_5453_4947; // "DUNITSIG"
pub const SIGFRAME_SIZE: usize = 1088;
const SIGINFO_OFFSET: usize = 16;
const UCONTEXT_OFFSET: usize = 144;
const UCONTEXT_SIZE: usize = 936;
const USER_RFLAGS_MASK: u64 = 0x0000_0000_0025_0FD5;

#[derive(Clone, Copy, Default)]
pub struct SignalAction {
    pub handler: u64,
    pub flags: u64,
    pub restorer: u64,
    pub mask: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum BlockedWaitKind {
    Sleep,
    WaitEvent,
    Futex,
    Poll,
    WaitSet,
    PipeIo,
    SigSuspend,
}

#[derive(Clone, Copy, Default)]
pub struct SignalPayload {
    pub signo: i32,
    pub code: i32,
    pub pid: i32,
    pub uid: u32,
    pub addr: u64,
    pub trapno: u64,
    pub err: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DefaultDisposition {
    Terminate,
    Ignore,
}

const fn default_disposition(sig: i32) -> DefaultDisposition {
    match sig {
        SIGCHLD | SIGCONT | SIGURG | SIGWINCH => DefaultDisposition::Ignore,
        _ => DefaultDisposition::Terminate,
    }
}

pub const fn sig_bit(sig: i32) -> u64 {
    if sig >= 1 && sig <= MAX_SIGNAL as i32 {
        1u64 << (sig as u32 - 1)
    } else {
        0
    }
}

pub struct ProcessSignals {
    pub actions: [SignalAction; MAX_SIGNAL],
    pub pending: u64,
    pub info: BTreeMap<u8, SignalPayload>,
}

impl ProcessSignals {
    pub const fn new() -> Self {
        Self {
            actions: [SignalAction {
                handler: SIG_DFL,
                flags: 0,
                restorer: 0,
                mask: 0,
            }; MAX_SIGNAL],
            pending: 0,
            info: BTreeMap::new(),
        }
    }

    pub fn clone_for_fork(&self) -> Self {
        Self {
            actions: self.actions,
            pending: 0,
            info: BTreeMap::new(),
        }
    }

    pub fn reset_for_exec(&mut self) {
        for action in &mut self.actions {
            let handler = if action.handler == SIG_IGN { SIG_IGN } else { SIG_DFL };
            *action = SignalAction { handler, ..SignalAction::default() };
        }
        // Process-directed pending notifications belong to the same PID.
    }

    pub fn action(&self, sig: i32) -> Option<SignalAction> {
        if (1..=MAX_SIGNAL as i32).contains(&sig) {
            Some(self.actions[(sig - 1) as usize])
        } else {
            None
        }
    }

    pub fn is_ignored(&self, sig: i32) -> bool {
        let Some(act) = self.action(sig) else {
            return true;
        };
        if act.handler == SIG_IGN {
            return true;
        }
        act.handler == SIG_DFL && default_disposition(sig) == DefaultDisposition::Ignore
    }
}

#[derive(Clone)]
pub struct ThreadSignalState {
    pub mask: u64,
    pub saved_suspend_mask: Option<u64>,
    pub pending: u64,
    pub info: BTreeMap<u8, SignalPayload>,
    pub altstack_sp: u64,
    pub altstack_size: u64,
    pub altstack_flags: i32,
    pub interrupted_wait: Option<BlockedWaitKind>,
}

impl ThreadSignalState {
    pub const fn new() -> Self {
        Self {
            mask: 0,
            saved_suspend_mask: None,
            pending: 0,
            info: BTreeMap::new(),
            altstack_sp: 0,
            altstack_size: 0,
            altstack_flags: SS_DISABLE,
            interrupted_wait: None,
        }
    }

    pub fn inherit_for_thread(&self) -> Self {
        Self {
            mask: self.mask,
            saved_suspend_mask: None,
            pending: 0,
            info: BTreeMap::new(),
            altstack_sp: 0,
            altstack_size: 0,
            altstack_flags: SS_DISABLE,
            interrupted_wait: None,
        }
    }

    pub(super) fn reset_for_exec(&mut self) {
        self.saved_suspend_mask = None;
        self.altstack_sp = 0;
        self.altstack_size = 0;
        self.altstack_flags = SS_DISABLE;
        self.interrupted_wait = None;
        // Mask and thread-directed pending notifications survive a new image.
    }

    pub fn on_altstack(&self, rsp: u64) -> bool {
        self.altstack_flags != SS_DISABLE
            && self.altstack_size > 0
            && rsp >= self.altstack_sp
            && rsp < self.altstack_sp.saturating_add(self.altstack_size)
    }
}

/// Only the two child signal bitsets can cross the POSIX spawn boundary.
/// No parent handler pointer, pending notification, alternate stack, or
/// process/thread authority is copied into the new process.
pub(crate) struct SpawnSignalState {
    ignored: u64,
    mask: u64,
}

impl SpawnSignalState {
    pub(crate) fn capture(defaults: u64, mask: Option<u64>) -> Result<Self, ProcessError> {
        // The current thread holds the owner's shared disposition table.
        // Its own mask and the table are copied while both are locked.
        with_current_thread(|thread| {
            let shared = thread.shared_signals.lock();
            let ignored = shared.actions.iter().enumerate().fold(0u64, |bits, (i, action)| {
                if action.handler == SIG_IGN { bits | (1u64 << i) } else { bits }
            });
            Self {
                ignored: ignored & !defaults & !UNMASKABLE,
                mask: mask.unwrap_or(thread.signal_state.mask) & !UNMASKABLE,
            }
        }).ok_or(ProcessError::NoCurrentProcess)
    }

    /// The caller is the record constructor, before registry insertion:
    /// the fresh child's own default dispositions and zero pending state
    /// already exist. Preserve only explicit ignores, never their flags.
    pub(super) fn initialize_new_child(self, child: &mut Process) {
        child.signal_state.mask = self.mask;
        let mut shared = child.shared_signals.lock();
        for (i, action) in shared.actions.iter_mut().enumerate() {
            if self.ignored & (1u64 << i) != 0 {
                *action = SignalAction { handler: SIG_IGN, ..SignalAction::default() };
            }
        }
    }
}

pub enum PreRunSignal {
    Continue,
    Delivered,
    Terminate(i32),
}

struct PreparedDelivery {
    frame_addr: u64,
    bytes: [u8; SIGFRAME_SIZE],
    new_context: CpuContext,
    new_mask: u64,
}

fn next_deliverable(thread: &ThreadSignalState, proc_sigs: &ProcessSignals) -> Option<(i32, bool)> {
    let blocked = thread.mask & !UNMASKABLE;
    let thread_ready = thread.pending & !blocked;
    if thread_ready != 0 {
        let bit = thread_ready.trailing_zeros() as i32;
        return Some((bit + 1, false));
    }
    let proc_ready = proc_sigs.pending & !blocked;
    if proc_ready != 0 {
        let bit = proc_ready.trailing_zeros() as i32;
        return Some((bit + 1, true));
    }
    None
}

pub(crate) fn has_deliverable_locked(process: &Process) -> bool {
    let shared = process.shared_signals.lock();
    next_deliverable(&process.signal_state, &shared).is_some()
}

pub(crate) fn deliverable_restarts_pipe_locked(process: &Process) -> bool {
    let shared = process.shared_signals.lock();
    let Some((sig, _)) = next_deliverable(&process.signal_state, &shared) else {
        return false;
    };
    let Some(act) = shared.action(sig) else {
        return false;
    };
    act.handler > SIG_IGN && (act.flags & SA_RESTART != 0)
}

pub fn current_has_deliverable() -> bool {
    let Some(entity) = current_entity_id() else {
        return false;
    };
    with_task_record(entity, |process, _| Ok(has_deliverable_locked(process))).unwrap_or(false)
}

pub fn sigaction(
    sig: i32,
    new_action: Option<SignalAction>,
) -> Result<SignalAction, ProcessError> {
    if !(1..=MAX_SIGNAL as i32).contains(&sig) || sig == SIGKILL || sig == SIGSTOP {
        return Err(ProcessError::InvalidUserContext);
    }
    let owner = current_pid().ok_or(ProcessError::NoCurrentProcess)?;
    with_process_mut(owner, |process| {
        let mut shared = process.shared_signals.lock();
        let idx = (sig - 1) as usize;
        let old = shared.actions[idx];
        if let Some(mut act) = new_action {
            act.mask &= !UNMASKABLE;
            shared.actions[idx] = act;
            if act.handler == SIG_IGN
                || (act.handler == SIG_DFL && default_disposition(sig) == DefaultDisposition::Ignore)
            {
                let bit = sig_bit(sig);
                shared.pending &= !bit;
                shared.info.remove(&(sig as u8));
            }
        }
        Ok(old)
    })
}

pub fn sigprocmask(how: i32, set: Option<u64>) -> Result<u64, ProcessError> {
    with_current_thread_mut(|thread| {
        let old = thread.signal_state.mask & !UNMASKABLE;
        if let Some(mask) = set {
            let clean = mask & !UNMASKABLE;
            match how {
                SIG_BLOCK => thread.signal_state.mask |= clean,
                SIG_UNBLOCK => thread.signal_state.mask &= !clean,
                SIG_SETMASK => thread.signal_state.mask = clean,
                _ => return Err(ProcessError::InvalidUserContext),
            }
        }
        Ok(old)
    })
    .ok_or(ProcessError::NoCurrentProcess)?
}

pub fn sigpending() -> Result<u64, ProcessError> {
    let entity = current_entity_id().ok_or(ProcessError::NoCurrentProcess)?;
    with_task_record(entity, |process, _| {
        let shared = process.shared_signals.lock();
        Ok(process.signal_state.pending | shared.pending)
    })
}

pub fn sigaltstack(
    new_sp: Option<(u64, i32, u64)>,
    current_rsp: u64,
) -> Result<(u64, i32, u64), ProcessError> {
    with_current_thread_mut(|thread| {
        let on_stack = thread.signal_state.on_altstack(current_rsp);
        let old_flags = if thread.signal_state.altstack_flags & SS_DISABLE != 0 {
            SS_DISABLE
        } else if on_stack {
            SS_ONSTACK
        } else {
            0
        };
        let old = (
            thread.signal_state.altstack_sp,
            old_flags,
            thread.signal_state.altstack_size,
        );
        if let Some((sp, flags, size)) = new_sp {
            if on_stack {
                return Err(ProcessError::Busy);
            }
            if flags & !(SS_DISABLE | SS_ONSTACK) != 0 {
                return Err(ProcessError::InvalidUserContext);
            }
            if flags & SS_DISABLE != 0 {
                thread.signal_state.altstack_sp = 0;
                thread.signal_state.altstack_size = 0;
                thread.signal_state.altstack_flags = SS_DISABLE;
            } else {
                if size < MINSIGSTKSZ {
                    return Err(ProcessError::OutOfMemory);
                }
                thread.signal_state.altstack_sp = sp;
                thread.signal_state.altstack_size = size;
                thread.signal_state.altstack_flags = 0;
            }
        }
        Ok(old)
    })
    .ok_or(ProcessError::NoCurrentProcess)?
}

pub fn send_signal_to_process(target_pid: ProcessId, sig: i32, caller_pid: i32) -> Result<(), ProcessError> {
    if !(0..=MAX_SIGNAL as i32).contains(&sig) {
        return Err(ProcessError::InvalidUserContext);
    }
    let cancel_group = sig == SIGKILL && Some(target_pid) != current_pid();
    let is_sibling = |record: &&ProcessRecord| {
        record.owner == Some(target_pid)
            && !matches!(record.state, ProcessState::Dead | ProcessState::Reaped)
    };
    let mut candidates = alloc::vec::Vec::new();
    let owner_task = loop {
        let table = process_table();
        let index = process_record_index(&table, target_pid).ok_or(ProcessError::NoSuchProcess)?;
        let owner = &table[index];
        if owner.owner.is_some() || matches!(owner.state, ProcessState::Dead | ProcessState::Reaped) {
            return Err(ProcessError::NoSuchProcess);
        }
        let owner_task = owner.process.clone().ok_or(ProcessError::NoSuchProcess)?;
        if sig == 0 {
            return Ok(());
        }
        if cancel_group {
            break owner_task;
        }
        // Allocation and destruction stay outside the metadata guard.
        let count = table.iter().filter(is_sibling).count();
        if candidates.capacity() < count {
            drop(table);
            drop(owner_task);
            candidates.try_reserve_exact(count).map_err(|_| ProcessError::OutOfMemory)?;
            continue;
        }
        candidates.extend(table.iter().filter(is_sibling).map(|record| record.pid));
        break owner_task;
    };
    let payload = SignalPayload {
        signo: sig,
        code: if sig == SIGKILL { SI_KERNEL } else { SI_USER },
        pid: caller_pid,
        uid: 0,
        addr: 0,
        trapno: 0,
        err: 0,
    };
    let bit = sig_bit(sig);
    let owner_unmasked = {
        let owner = owner_task.lock();
        registry::validate(target_pid, &owner_task)?;
        if matches!(owner.state, ProcessState::Dead | ProcessState::Reaped) {
            return Err(ProcessError::NoSuchProcess);
        }
        let mut shared = owner.shared_signals.lock();
        if sig != SIGKILL && shared.is_ignored(sig) {
            return Ok(());
        }
        shared.pending |= bit;
        shared.info.insert(sig as u8, payload);
        owner.signal_state.mask & !UNMASKABLE & bit == 0
    };
    if cancel_group {
        execution::cancel_group_and_notify(target_pid, -SIGKILL);
    } else if owner_unmasked {
        wake_signal_waiter(target_pid);
    } else {
        // Threads also take their own task lock before shared signal state.
        // Release the owner's task and shared state before checking siblings.
        if let Some(tid) = candidates.into_iter().find(|&tid| {
            super::current_access::with_process(tid, |thread| {
                thread.signal_state.mask & !UNMASKABLE & bit == 0
                    && !matches!(thread.state, ProcessState::Dead | ProcessState::Reaped)
            }).unwrap_or(false)
        }) {
            wake_signal_waiter(tid);
        }
    }
    Ok(())
}

pub fn send_signal_to_thread(target_tid: ProcessId, sig: i32, caller_pid: i32) -> Result<(), ProcessError> {
    if !(0..=MAX_SIGNAL as i32).contains(&sig) {
        return Err(ProcessError::InvalidUserContext);
    }
    let task = {
        let table = process_table();
        let Some(index) = process_record_index(&table, target_tid) else {
            return Err(ProcessError::NoSuchProcess);
        };
        if matches!(table[index].state, ProcessState::Dead | ProcessState::Reaped) {
            return Err(ProcessError::NoSuchProcess);
        }
        table[index].process.clone().ok_or(ProcessError::NoSuchProcess)?
    };
    if sig == 0 {
        return Ok(());
    }
    let payload = SignalPayload {
        signo: sig,
        code: SI_TKILL,
        pid: caller_pid,
        uid: 0,
        addr: 0,
        trapno: 0,
        err: 0,
    };
    let bit = sig_bit(sig);
    let mut should_wake = false;
    {
        let mut thread = task.lock();
        let is_ignored = {
            let shared = thread.shared_signals.lock();
            sig != SIGKILL && shared.is_ignored(sig)
        };
        if is_ignored {
            return Ok(());
        }
        thread.signal_state.pending |= bit;
        thread.signal_state.info.insert(sig as u8, payload);
        if (thread.signal_state.mask & !UNMASKABLE) & bit == 0 {
            should_wake = true;
        }
    }
    if should_wake {
        wake_signal_waiter(target_tid);
    }
    Ok(())
}

fn wake_signal_waiter(target: ProcessId) {
    wait_queue::wake_matching(
        &WAIT_QUEUE,
        |entry| entry.entity == target,
        1,
        parking::wake_signal_entry,
    );
    let active_cpu = {
        let records = process_table();
        process_record_index(&records, target)
            .and_then(|index| records[index].execution.active_cpu())
    };
    // A runnable peer is not required for signal delivery. A CPU-bound task
    // can remain in userspace on its own CPU until it gets a reschedule IPI.
    if let Some(cpu) = active_cpu.filter(|&cpu| cpu != crate::cpu::index()) {
        let _ = crate::cpu::reschedule::request(cpu);
    }
}

fn adjust_context_for_interrupt(
    ctx: &mut CpuContext,
    kind: BlockedWaitKind,
    restarts_pipe: bool,
    signal_state: &mut ThreadSignalState,
) {
    let ein = (-crate::syscall::EINTR.abs()) as u64;
    match kind {
        BlockedWaitKind::Sleep | BlockedWaitKind::WaitEvent | BlockedWaitKind::Futex => {
            ctx.rax = ein;
        }
        BlockedWaitKind::Poll | BlockedWaitKind::WaitSet | BlockedWaitKind::SigSuspend => {
            if matches!(kind, BlockedWaitKind::SigSuspend) {
                if let Some(saved) = signal_state.saved_suspend_mask.take() {
                    signal_state.mask = saved;
                }
            }
            ctx.rip = ctx.rcx;
            ctx.rax = ein;
        }
        BlockedWaitKind::PipeIo => {
            if !restarts_pipe {
                ctx.rip = ctx.rcx;
                ctx.rax = ein;
            }
        }
    }
}

fn encode_ucontext_and_siginfo(
    frame_addr: u64,
    ctx: &CpuContext,
    fpu_bytes: &[u8; 512],
    saved_mask: u64,
    payload: SignalPayload,
    altstack: (u64, i32, u64),
    restorer: u64,
) -> [u8; SIGFRAME_SIZE] {
    let mut buf = [0u8; SIGFRAME_SIZE];
    buf[0..8].copy_from_slice(&restorer.to_le_bytes());
    buf[8..16].copy_from_slice(&SIGFRAME_MAGIC.to_le_bytes());

    // siginfo_t at SIGINFO_OFFSET (16), length 128
    let si = &mut buf[SIGINFO_OFFSET..SIGINFO_OFFSET + 128];
    si[0..4].copy_from_slice(&payload.signo.to_le_bytes());
    si[4..8].copy_from_slice(&0i32.to_le_bytes());
    si[8..12].copy_from_slice(&payload.code.to_le_bytes());
    if payload.addr != 0
        || matches!(payload.signo, SIGSEGV | SIGBUS | SIGFPE | SIGILL)
    {
        si[16..24].copy_from_slice(&payload.addr.to_le_bytes());
    } else {
        si[16..20].copy_from_slice(&payload.pid.to_le_bytes());
        si[20..24].copy_from_slice(&payload.uid.to_le_bytes());
    }

    // ucontext_t at UCONTEXT_OFFSET (144), length 936
    let uc = &mut buf[UCONTEXT_OFFSET..UCONTEXT_OFFSET + UCONTEXT_SIZE];
    uc[16..24].copy_from_slice(&altstack.0.to_le_bytes());
    uc[24..28].copy_from_slice(&altstack.1.to_le_bytes());
    uc[32..40].copy_from_slice(&altstack.2.to_le_bytes());

    let gregs = [
        ctx.r8, ctx.r9, ctx.r10, ctx.r11, ctx.r12, ctx.r13, ctx.r14, ctx.r15,
        ctx.rdi, ctx.rsi, ctx.rbp, ctx.rbx, ctx.rdx, ctx.rax, ctx.rcx, ctx.rsp,
        ctx.rip, ctx.rflags, 0x23u64, payload.err, payload.trapno, saved_mask,
        payload.addr,
    ];
    for (i, reg) in gregs.iter().enumerate() {
        let off = 40 + i * 8;
        uc[off..off + 8].copy_from_slice(&reg.to_le_bytes());
    }
    let uctx_user_addr = frame_addr + UCONTEXT_OFFSET as u64;
    let fpregs_ptr = uctx_user_addr + 424;
    uc[224..232].copy_from_slice(&fpregs_ptr.to_le_bytes());
    uc[296..304].copy_from_slice(&saved_mask.to_le_bytes());
    uc[424..936].copy_from_slice(fpu_bytes);

    buf
}

fn prepare_delivery_locked(
    process: &mut Process,
    context: &mut CpuContext,
    fpu_bytes: &[u8; 512],
    wait_resume: Option<wait_context::WaitResume>,
    retired_wait: &mut Option<NativeWaitInvocation>,
) -> Result<Option<PreparedDelivery>, i32> {
    let (sig, action, payload) = {
        let mut shared = process.shared_signals.lock();
        let Some((sig, from_proc)) = next_deliverable(&process.signal_state, &shared) else {
            return Ok(None);
        };
        let index = (sig - 1) as usize;
        let action = shared.actions[index];
        // Claim the delivery before unlocking for user copy. A sibling may
        // claim another pending signal and a new send may set this bit again.
        let payload = if from_proc {
            shared.pending &= !sig_bit(sig);
            shared.info.remove(&(sig as u8))
        } else {
            process.signal_state.pending &= !sig_bit(sig);
            process.signal_state.info.remove(&(sig as u8))
        };
        if action.handler > SIG_IGN && action.restorer != 0 && action.flags & SA_RESETHAND != 0 {
            shared.actions[index] = SignalAction::default();
        }
        (sig, action, payload.unwrap_or_default())
    };
    if action.handler == SIG_IGN
        || (action.handler == SIG_DFL && default_disposition(sig) == DefaultDisposition::Ignore)
    {
        return Ok(None);
    }
    if action.handler == SIG_DFL || sig == SIGKILL {
        return Err(sig);
    }
    if action.restorer == 0 {
        return Err(sig);
    }

    let restarts_pipe = action.flags & SA_RESTART != 0;
    // The dispatcher can name the sleeping native invocation even when an
    // ordinary producer already woke it and cleared interrupted_wait.
    let native_wait = wait_resume.and_then(|resume| {
        wait_context::interrupt_async_wait(&mut process.wait_set, resume, context)
    });
    if let Some(wait) = native_wait {
        *retired_wait = Some(wait);
    } else if let Some(kind) = process.signal_state.interrupted_wait.take() {
        adjust_context_for_interrupt(context, kind, restarts_pipe, &mut process.signal_state);
    }

    let saved_mask = process
        .signal_state
        .saved_suspend_mask
        .take()
        .unwrap_or(process.signal_state.mask);
    let on_stack = process.signal_state.on_altstack(context.rsp);
    let sp = if (action.flags & SA_ONSTACK != 0)
        && process.signal_state.altstack_flags != SS_DISABLE
        && process.signal_state.altstack_size >= MINSIGSTKSZ
        && !on_stack
    {
        process
            .signal_state
            .altstack_sp
            .saturating_add(process.signal_state.altstack_size)
    } else {
        context.rsp.saturating_sub(128)
    };
    let Some(raw) = sp.checked_sub(SIGFRAME_SIZE as u64) else {
        return Err(SIGSEGV);
    };
    let frame_addr = (raw & !15u64).saturating_sub(8);
    if frame_addr < 0x1000 {
        return Err(SIGSEGV);
    }

    let cur_alt = (
        process.signal_state.altstack_sp,
        if process.signal_state.altstack_flags & SS_DISABLE != 0 {
            SS_DISABLE
        } else if on_stack {
            SS_ONSTACK
        } else {
            0
        },
        process.signal_state.altstack_size,
    );
    let payload = if payload.signo == 0 {
        SignalPayload { signo: sig, ..payload }
    } else {
        payload
    };
    let bytes = encode_ucontext_and_siginfo(
        frame_addr,
        context,
        fpu_bytes,
        saved_mask,
        payload,
        cur_alt,
        action.restorer,
    );

    let mut new_context = *context;
    new_context.rip = action.handler;
    new_context.rsp = frame_addr;
    new_context.rdi = sig as u64;
    if action.flags & SA_SIGINFO != 0 {
        new_context.rsi = frame_addr + SIGINFO_OFFSET as u64;
        new_context.rdx = frame_addr + UCONTEXT_OFFSET as u64;
    } else {
        new_context.rsi = 0;
        new_context.rdx = 0;
    }
    new_context.rflags = (context.rflags & !0x400u64) | 0x200u64;

    let mut new_mask = (process.signal_state.mask | action.mask) & !UNMASKABLE;
    if action.flags & SA_NODEFER == 0 {
        new_mask |= sig_bit(sig);
    }

    Ok(Some(PreparedDelivery {
        frame_addr,
        bytes,
        new_context,
        new_mask,
    }))
}

/// Called right before `run_user_context` (with active address space mapped in CR3).
pub(super) fn deliver_before_run(
    entity: ProcessId,
    frame_ctx: &mut CpuContext,
    fpu: &FpuState,
    wait_resume: Option<wait_context::WaitResume>,
) -> PreRunSignal {
    let fpu_bytes = unsafe { fpu.snapshot() };
    let prepared = {
        let mut retired_wait = None;
        let res = with_task_record(entity, |process, _| {
            let mut ctx = *frame_ctx;
            match prepare_delivery_locked(process, &mut ctx, &fpu_bytes, wait_resume, &mut retired_wait) {
                Ok(val) => Ok(Ok(val)),
                Err(fatal_sig) => Ok(Err(fatal_sig)),
            }
        });
        // Both normal delivery and frame preparation failures may detach a
        // snapshot. Retire it without task/registry locks before exposing it
        // to the signal handler, including when output copy fails.
        drop(retired_wait);
        match res {
            Ok(Ok(Some(prep))) => prep,
            Ok(Ok(None)) => {
                // Ensure interrupted_wait doesn't linger across non-signal resume
                let _ = with_task_record(entity, |process, _| {
                    if let Some(kind) = process.signal_state.interrupted_wait.take() {
                        if matches!(kind, BlockedWaitKind::SigSuspend) {
                            if let Some(saved) = process.signal_state.saved_suspend_mask.take() {
                                process.signal_state.mask = saved;
                            }
                            frame_ctx.rip = frame_ctx.rcx;
                            frame_ctx.rax = (-4i64) as u64;
                            process.context = *frame_ctx;
                        }
                    }
                    Ok(())
                });
                return PreRunSignal::Continue;
            }
            Ok(Err(fatal_sig)) => return PreRunSignal::Terminate(fatal_sig),
            Err(_) => return PreRunSignal::Continue,
        }
    };

    if crate::syscall::copy_buffer_to_user(prepared.frame_addr as *mut u8, &prepared.bytes).is_err() {
        return PreRunSignal::Terminate(SIGSEGV);
    }

    let _ = with_task_record(entity, |process, _| {
        process.signal_state.mask = prepared.new_mask;
        process.context = prepared.new_context;
        Ok(())
    });
    *frame_ctx = prepared.new_context;
    unsafe {
        fpu.reset();
    }
    PreRunSignal::Delivered
}

/// Handle a synchronous user hardware exception via installed signal handler, if any.
/// Preserve the original hardware-fault frame. After HAL handback, dispatch
/// retires an abandoned native wait before it can enter this handler.
/// Returns true if delivered into `process.context` and escaped via preemption yield.
pub fn try_deliver_fault(
    frame: &crate::interrupts::InterruptFrame,
    sig: i32,
    si_code: i32,
    fault_addr: u64,
) -> bool {
    if (frame.cs & 3) != 3 || unsafe { crate::hal::syscall_get_escape_active() } == 0 {
        return false;
    }
    let Some(entity) = current_entity_id() else {
        return false;
    };
    let fault_ctx = CpuContext::from_interrupt(frame);
    let (action, fpu_arc, on_stack, saved_mask, alt) = {
        let Ok(res) = with_task_record(entity, |process, record| {
            if record.state != ProcessState::Running || process.is_kernel {
                return Err(ProcessError::NotRunnable);
            }
            let blocked = process.signal_state.mask & !UNMASKABLE;
            let bit = sig_bit(sig);
            let mut shared = process.shared_signals.lock();
            let index = (sig - 1) as usize;
            let act = shared.actions[index];
            if act.handler <= SIG_IGN || (blocked & bit) != 0 || act.restorer == 0 {
                return Err(ProcessError::InvalidUserContext);
            }
            if act.flags & SA_RESETHAND != 0 {
                shared.actions[index] = SignalAction::default();
            }
            let on_stack = process.signal_state.on_altstack(fault_ctx.rsp);
            let cur_alt = (
                process.signal_state.altstack_sp,
                if process.signal_state.altstack_flags & SS_DISABLE != 0 {
                    SS_DISABLE
                } else if on_stack {
                    SS_ONSTACK
                } else {
                    0
                },
                process.signal_state.altstack_size,
            );
            Ok((
                act,
                process.fpu_state.clone(),
                on_stack,
                process.signal_state.mask,
                cur_alt,
            ))
        }) else {
            return false;
        };
        res
    };

    let fpu_bytes = unsafe { fpu_arc.snapshot() };
    let sp = if (action.flags & SA_ONSTACK != 0)
        && alt.1 != SS_DISABLE
        && alt.2 >= MINSIGSTKSZ
        && !on_stack
    {
        alt.0.saturating_add(alt.2)
    } else {
        fault_ctx.rsp.saturating_sub(128)
    };
    let Some(raw) = sp.checked_sub(SIGFRAME_SIZE as u64) else {
        return false;
    };
    let frame_addr = (raw & !15u64).saturating_sub(8);
    if frame_addr < 0x1000 {
        return false;
    }

    let payload = SignalPayload {
        signo: sig,
        code: si_code,
        pid: 0,
        uid: 0,
        addr: fault_addr,
        trapno: frame.int_no,
        err: frame.err_code,
    };
    let bytes = encode_ucontext_and_siginfo(
        frame_addr,
        &fault_ctx,
        &fpu_bytes,
        saved_mask,
        payload,
        alt,
        action.restorer,
    );
    if crate::syscall::copy_buffer_to_user(frame_addr as *mut u8, &bytes).is_err() {
        return false;
    }

    let mut handler_ctx = fault_ctx;
    handler_ctx.rip = action.handler;
    handler_ctx.rsp = frame_addr;
    handler_ctx.rdi = sig as u64;
    if action.flags & SA_SIGINFO != 0 {
        handler_ctx.rsi = frame_addr + SIGINFO_OFFSET as u64;
        handler_ctx.rdx = frame_addr + UCONTEXT_OFFSET as u64;
    } else {
        handler_ctx.rsi = 0;
        handler_ctx.rdx = 0;
    }
    handler_ctx.rflags = (fault_ctx.rflags & !0x400u64) | 0x200u64;

    let mut new_mask = (saved_mask | action.mask) & !UNMASKABLE;
    if action.flags & SA_NODEFER == 0 {
        new_mask |= sig_bit(sig);
    }

    if with_task_record(entity, |process, record| {
        if record.state != ProcessState::Running {
            return Err(ProcessError::NotRunnable);
        }
        process.context = handler_ctx;
        process.signal_state.mask = new_mask;
        unsafe {
            process.fpu_state.reset();
        }
        record.state = ProcessState::Ready;
        process.state = ProcessState::Ready;
        Ok(())
    })
    .is_err()
    {
        return false;
    }
    let _ = scheduler::enqueue_ready(entity);
    crate::cpu::runtime()
        .yield_requested
        .store(true, Ordering::SeqCst);
    crate::cpu::runtime()
        .preempt_switch_requested
        .store(true, Ordering::SeqCst);
    crate::cpu::runtime()
        .schedule_hint
        .store(entity.0, Ordering::SeqCst);
    true
}

pub fn sigreturn(user_rsp: u64) -> Result<(), ProcessError> {
    let frame_addr = user_rsp.checked_sub(8).ok_or(ProcessError::InvalidUserContext)?;
    let bytes = crate::syscall::copy_buffer_from_user(frame_addr as *const u8, SIGFRAME_SIZE)
        .map_err(|_| ProcessError::InvalidMemoryRange)?;
    let magic = u64::from_le_bytes(bytes[8..16].try_into().unwrap());
    if magic != SIGFRAME_MAGIC {
        return Err(ProcessError::InvalidUserContext);
    }
    let uc = &bytes[UCONTEXT_OFFSET..UCONTEXT_OFFSET + UCONTEXT_SIZE];
    let mut gregs = [0u64; 18];
    for (i, slot) in gregs.iter_mut().enumerate() {
        let off = 40 + i * 8;
        *slot = u64::from_le_bytes(uc[off..off + 8].try_into().unwrap());
    }
    let restored_mask = u64::from_le_bytes(uc[296..304].try_into().unwrap()) & !UNMASKABLE;
    let mut restored_fpu = [0u8; 512];
    restored_fpu.copy_from_slice(&uc[424..936]);

    let restored_ctx = CpuContext {
        r8: gregs[0],
        r9: gregs[1],
        r10: gregs[2],
        r11: gregs[3],
        r12: gregs[4],
        r13: gregs[5],
        r14: gregs[6],
        r15: gregs[7],
        rdi: gregs[8],
        rsi: gregs[9],
        rbp: gregs[10],
        rbx: gregs[11],
        rdx: gregs[12],
        rax: gregs[13],
        rcx: gregs[14],
        rsp: gregs[15],
        rip: gregs[16],
        rflags: (gregs[17] & USER_RFLAGS_MASK) | 0x202u64,
    };
    if restored_ctx.rip >= crate::syscall::USER_SPACE_END
        || restored_ctx.rsp >= crate::syscall::USER_SPACE_END
        || restored_ctx.rip == 0
        || restored_ctx.rsp == 0
    {
        return Err(ProcessError::InvalidUserContext);
    }

    let entity = current_entity_id().ok_or(ProcessError::NoCurrentProcess)?;
    with_task_record(entity, |process, record| {
        if record.state != ProcessState::Running || process.is_kernel {
            return Err(ProcessError::NotRunnable);
        }
        process.context = restored_ctx;
        process.signal_state.mask = restored_mask;
        unsafe {
            process.fpu_state.replace(&restored_fpu);
        }
        record.state = ProcessState::Ready;
        process.state = ProcessState::Ready;
        Ok(())
    })?;
    let _ = scheduler::enqueue_ready(entity);
    crate::cpu::runtime()
        .yield_requested
        .store(true, Ordering::SeqCst);
    crate::cpu::runtime()
        .schedule_hint
        .store(entity.0, Ordering::SeqCst);
    Ok(())
}

pub fn arm_signal_termination(entity: ProcessId, sig: i32) {
    let owner = owner_of(entity).unwrap_or(entity);
    execution::cancel_group_and_notify(owner, -sig);
    crate::cpu::runtime().exit_code.store(-sig, Ordering::SeqCst);
    crate::cpu::runtime().exit_kind.store(6, Ordering::SeqCst);
    crate::cpu::runtime().exit_requested.store(true, Ordering::SeqCst);
}
