//! Native wait restart ownership at the scheduler and syscall boundaries.
use super::*;
use wait_call::{RestartSite, WaitCallSlot, WaitSyscallFrame};

pub(crate) use wait_call::WaitInvocationId;
pub(super) use wait_call::WaitResume;
pub(crate) type NativeWaitInvocation = wait_call::WaitInvocation<Box<crate::syscall::wait_set::Pending>>;
pub(super) type NativeWaitSlot = WaitCallSlot<Box<crate::syscall::wait_set::Pending>>;

const NATIVE_WAIT_NUMBER: u64 = crate::syscall::Syscall::WaitSetWait as u64;

fn syscall_frame(context: &CpuContext) -> WaitSyscallFrame {
    WaitSyscallFrame {
        rax: context.rax, rip: context.rip, rcx: context.rcx, rsp: context.rsp,
        args: [context.rdi, context.rsi, context.rdx, context.r10, context.r8, context.r9],
    }
}

pub(super) fn restart_site(context: &CpuContext) -> Option<RestartSite> {
    syscall_frame(context).restart_site(NATIVE_WAIT_NUMBER)
}

pub(super) fn interrupt_async_wait(
    slot: &mut NativeWaitSlot, resume: WaitResume, context: &mut CpuContext,
) -> Option<NativeWaitInvocation> {
    let mut frame = syscall_frame(context);
    let call = frame.interrupt(slot, resume, NATIVE_WAIT_NUMBER, crate::syscall::EINTR as u64)?;
    context.rip = frame.rip;
    context.set_result_bits(frame.rax);
    Some(call)
}

pub(super) fn arm(resume: WaitResume) {
    // No instruction, argument, or return trampoline in userspace creates
    // this ID. Dispatch installed it before handing its saved context to HAL.
    crate::cpu::runtime().wait_resume.store(resume.id().raw(), Ordering::Relaxed);
}

pub(crate) fn take_armed_wait() -> Option<WaitInvocationId> {
    let armed = &crate::cpu::runtime().wait_resume;
    if armed.load(Ordering::Relaxed) == 0 {
        return None;
    }
    WaitInvocationId::from_raw(armed.swap(0, Ordering::Relaxed))
}

pub(crate) fn take_current_wait(id: Option<WaitInvocationId>) -> Option<Option<NativeWaitInvocation>> {
    let Some(id) = id else {
        return with_current_thread(|_| None);
    };
    let mut restarted = CpuContext::new();
    unsafe { crate::hal::syscall_restart_user_context(&mut restarted); }
    let site = restart_site(&restarted);
    let (invocation, abandoned) = with_current_thread_mut(|thread| {
        let invocation = site.and_then(|site| thread.wait_set.take_matching(id, site));
        let abandoned = if invocation.is_none() { thread.wait_set.abandon(id) } else { None };
        (invocation, abandoned)
    })?;
    drop(abandoned);
    Some(invocation)
}

pub(crate) fn abandon_current_wait(id: WaitInvocationId) {
    drop(with_current_thread_mut(|thread| thread.wait_set.abandon(id)).flatten());
}

/// An IRQ may have handed back the exact saved restart before its syscall.
/// If the context moved on (including a synchronous handler dispatch), only
/// the last lease's abandoned snapshot is retired here, with IF and no lock.
pub(super) fn finish_dispatch(running_pid: ProcessId) {
    if let Some(id) = take_armed_wait() {
        let retired = with_process_mut(running_pid, |thread| {
            let same_restart = restart_site(&thread.context)
                .and_then(|site| thread.wait_set.for_context(site))
                .is_some_and(|resume| resume.id() == id);
            Ok(if same_restart { None } else { thread.wait_set.abandon(id) })
        }).ok().flatten();
        drop(retired);
    }
}
