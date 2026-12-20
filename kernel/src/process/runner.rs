//! User execution loop and HAL return requests.
use super::*;

pub fn exit_current_process(code: i32) -> Option<ProcessId> {
    with_current_process_mut(|process| {
        process.exit(code);
        process.pid
    })
}

pub fn request_current_user_exit(code: i32) -> Option<ProcessId> {
    let pid = with_current_process(|process| (!process.is_kernel).then_some(process.pid)).flatten()?;
    crate::cpu::runtime().exit_code.store(code, Ordering::SeqCst);
    crate::cpu::runtime().exit_kind.store(0, Ordering::SeqCst);
    crate::cpu::runtime().exit_requested.store(true, Ordering::SeqCst);
    Some(pid)
}

pub fn request_current_user_fault(fault: ProcessFault) -> Option<ProcessId> {
    let pid = with_current_process(|process| (!process.is_kernel).then_some(process.pid)).flatten()?;
    crate::cpu::runtime().exit_code.store(fault.exit_code(), Ordering::SeqCst);
    crate::cpu::runtime().exit_kind.store(fault_kind_to_i32(fault), Ordering::SeqCst);
    crate::cpu::runtime().exit_requested.store(true, Ordering::SeqCst);
    Some(pid)
}

pub fn user_fault_escape_requested() -> bool {
    crate::cpu::runtime().exit_requested.load(Ordering::SeqCst) && crate::cpu::runtime().exit_kind.load(Ordering::SeqCst) != 0
}

pub fn preempt_switch_requested() -> bool {
    crate::cpu::runtime().preempt_switch_requested.load(Ordering::SeqCst)
}

pub fn clear_preempt_switch() {
    crate::cpu::runtime().preempt_switch_requested.store(false, Ordering::SeqCst);
}

/// Runtime switch for diagnostics; normal operation is preemptive.
pub fn set_preemption_enabled(enabled: bool) {
    PREEMPTION_ENABLED.store(enabled, Ordering::SeqCst);
}

pub fn preemption_enabled() -> bool {
    PREEMPTION_ENABLED.load(Ordering::SeqCst)
}

/// Number of timer-driven context switches committed so far.
pub fn preemption_count() -> u64 {
    PREEMPTION_COUNT.load(Ordering::SeqCst)
}

/// Reset the preemption counter (used to bracket a smoke-test window).
pub fn reset_preemption_count() {
    PREEMPTION_COUNT.store(0, Ordering::SeqCst);
}

pub(super) fn take_process_exit_request() -> Option<(i32, ProcessExitStatus)> {
    if crate::cpu::runtime().exit_requested.swap(false, Ordering::SeqCst) {
        let code = crate::cpu::runtime().exit_code.load(Ordering::SeqCst);
        let kind = crate::cpu::runtime().exit_kind.swap(0, Ordering::SeqCst);
        let status = match kind {
            0 => ProcessExitStatus::Exited(code),
            value => ProcessExitStatus::Fault(fault_kind_from_i32(value, code)),
        };
        Some((code, status))
    } else {
        None
    }
}

pub(super) fn take_process_yield_request() -> bool {
    crate::cpu::runtime().yield_requested.swap(false, Ordering::SeqCst)
}

pub(super) fn take_schedule_hint() -> Option<ProcessId> {
    let pid = crate::cpu::runtime().schedule_hint.swap(0, Ordering::SeqCst);
    if pid == 0 {
        None
    } else {
        Some(ProcessId(pid))
    }
}

fn finalize_dispatched_task(
    next_pid: ProcessId,
    exit: ProcessExit,
    from_hal_return: bool,
    scope: &mut dispatch::DispatchScope,
    frame: dispatch::DispatchFrame,
) -> Result<(), ProcessError> {
    let owner = owner_of(next_pid).ok_or(ProcessError::NoSuchProcess)?;
    if owner == next_pid {
        finalization::begin_group_exit(exit, from_hal_return)?;
        execution::cancel_group_and_notify(owner, exit.status.exit_code());
        scope.restore_root();
        drop(frame);
        finalization::release_group_dispatch(owner);
    } else {
        finalization::begin_dispatched(exit, from_hal_return)?;
        let clear_tid = release_finished_thread(next_pid, from_hal_return)?;
        scope.restore_root();
        drop(frame);
        if clear_tid == 0 {
            finalization::publish(exit)?;
        } else {
            futex::publish_thread_exit(exit, owner, clear_tid)?;
        }
    }
    finish_group_exit(owner)
}

fn finish_group_exit(owner: ProcessId) -> Result<(), ProcessError> {
    if !finalization::claim_group_cleanup(owner) {
        return Ok(());
    }
    let (status, fds) = with_process_mut(owner, |finished| {
        let status = finished.status.expect("group exit status staged before cleanup");
        Ok((status, finished.take_fd_resources()))
    })?;
    let closed = fds.release();
    if closed > 0 {
        crate::memory::serial_write("[PROCESS-RUN] cleaned fds=");
        serial_write_usize(closed);
        crate::memory::serial_write("\r\n");
    }
    // Pending fd packets can own VFS descriptions or pipe ends independently
    // of the group's descriptor table. Retire them before reporting exit.
    crate::ipc::clear_messages_for_process(owner);
    cleanup_owned_threads(owner)?;
    let resources = with_process_mut(owner, |finished| Ok(finished.take_vm_resources()))?;
    drop(resources);
    let reaped_children = cleanup_prepared_children(owner);
    if reaped_children > 0 {
        crate::memory::serial_write("[PROCESS-RUN] reaped prepared children=");
        serial_write_usize(reaped_children);
        crate::memory::serial_write("\r\n");
    }
    finalization::publish(ProcessExit { pid: owner, status })
}

fn release_yielded_dispatch(
    pid: ProcessId,
    scope: &mut dispatch::DispatchScope,
    mut frame: dispatch::DispatchFrame,
) -> Result<(), ProcessError> {
    let owner = owner_of(pid);
    // A concurrent finalizer can claim this group as soon as the returned
    // lease drops, including on a park.
    scope.restore_root();
    if crate::cpu::runtime().exec_handoff.swap(false, Ordering::AcqRel) {
        let retired = with_process_mut(pid, |process| Ok(process.exec_retirement.take()))
            .expect("exec task stays admitted through HAL handback")
            .expect("exec handback stages old image");
        // New dispatch cannot start until old CR3/FPU pins and image-owned
        // mappings have been retired. Lease drop alone publishes Ready.
        let lease = frame.take_returned_lease().expect("returned exec lease");
        drop(frame);
        drop(retired);
        drop(lease);
    } else {
        drop(frame);
    }
    if let Some(owner) = owner {
        finish_group_exit(owner)?;
    }
    Ok(())
}

fn current_group_cancel_code(pid: ProcessId) -> Option<i32> {
    let table = registry::table();
    execution::group_cancel_code(&table, pid)
}

#[cfg(feature = "boot-smoke-tests")]
pub(super) fn run_ap_probe(pid: ProcessId) -> Result<(), ProcessError> {
    let mut scope = dispatch::DispatchScope::new()?;
    let mut frame = dispatch::prepare(pid)?;
    crate::cpu::runtime().current_pid.store(pid.0, Ordering::Release);
    unsafe { frame.run(&mut scope)? };
    if take_process_yield_request() {
        return release_yielded_dispatch(pid, &mut scope, frame);
    }
    let (_, status) = take_process_exit_request().ok_or(ProcessError::NotRunnable)?;
    finalize_dispatched_task(pid, ProcessExit { pid, status }, true, &mut scope, frame)
}

/// Run one reservation through hardware handback and resource retirement.
/// Ready-queue selection can race another CPU. The lease owns admission.
fn dispatch_once(
    scope: &mut dispatch::DispatchScope,
    pid: ProcessId,
) -> Result<(), ProcessError> {
    let mut frame = dispatch::prepare(pid)?;
    crate::cpu::runtime().current_pid.store(pid.0, Ordering::Release);
    let entered = if current_group_cancel_code(pid).is_some() {
        false
    } else {
        match unsafe { frame.run(scope) } {
            Ok(()) => true,
            Err(ProcessError::NotRunnable) if current_group_cancel_code(pid).is_some() => false,
            Err(error) => return Err(error),
        }
    };
    if !entered {
        let code = current_group_cancel_code(pid).ok_or(ProcessError::NotRunnable)?;
        let exit = ProcessExit { pid, status: ProcessExitStatus::Exited(code) };
        return finalize_dispatched_task(pid, exit, false, scope, frame);
    }

    #[cfg(feature = "boot-smoke-tests")]
    fault_irq_smoke::verify();

    if take_process_yield_request() {
        return release_yielded_dispatch(pid, scope, frame);
    }
    let status = match take_process_exit_request() {
        Some((_, status)) => status,
        None => with_process_mut(pid, |finished| {
            Ok(finished.status.unwrap_or(ProcessExitStatus::Fault(ProcessFault::Unknown)))
        })?,
    };
    finalize_dispatched_task(pid, ProcessExit { pid, status }, true, scope, frame)
}

fn stale_candidate(error: &ProcessError) -> bool {
    matches!(error, ProcessError::NotRunnable | ProcessError::NoSuchProcess | ProcessError::ProcessNotPrepared)
}

pub fn enter_user_process(pid: ProcessId) -> Result<ProcessExit, ProcessError> {
    let mut scope = dispatch::DispatchScope::new()?;
    let mut next = Some(pid);
    loop {
        crate::interrupts::service_deferred();
        if let Some(exit) = finalization::published_exit(pid) {
            return Ok(exit);
        }
        let candidate = next.take().filter(|candidate| is_pid_runnable(*candidate))
            .or_else(scheduler::pick_next_candidate)
            .ok_or(ProcessError::SchedulerUnavailable)?;
        if let Err(error) = dispatch_once(&mut scope, candidate) {
            if !stale_candidate(&error) {
                return Err(error);
            }
            continue;
        }
        next = take_schedule_hint().filter(|hint| *hint != candidate && is_pid_runnable(*hint))
            .or_else(|| (candidate != pid && is_pid_runnable(pid)).then_some(pid))
            .or_else(|| scheduler::pick_next_candidate_excluding(candidate));
    }
}

/// APs enter on their permanent kernel stack after boot-only probes finish.
#[no_mangle]
pub extern "C" fn kernel_ap_dispatch() -> ! {
    extern "C" { fn hal_mp_dispatch_timer(enabled: i32); }
    let mut scope = dispatch::DispatchScope::new().expect("AP dispatch scope");
    crate::cpu::record_dispatch_online();
    let mut next = None;
    let mut timer_armed = false;
    loop {
        let candidate = next.take().filter(|pid| is_pid_runnable(*pid))
            .or_else(scheduler::pick_next_candidate);
        let Some(pid) = candidate else {
            if timer_armed {
                unsafe { hal_mp_dispatch_timer(0) };
                timer_armed = false;
            }
            scheduler::halt_if(|| !scheduler::has_ready_tasks());
            continue;
        };
        // Keep the preemption tick running across busy dispatches. Mask it
        // before idle so idle CPUs only wake for work or an external IPI.
        if !timer_armed {
            unsafe { hal_mp_dispatch_timer(1) };
            timer_armed = true;
        }
        let result = dispatch_once(&mut scope, pid);
        if let Err(error) = result {
            assert!(stale_candidate(&error), "AP dispatch of {:?} failed: {:?}", pid, error);
        }
        next = take_schedule_hint();
    }
}

const fn fault_kind_from_i32(value: i32, code: i32) -> ProcessFault {
    match value {
        1 => ProcessFault::PageFault,
        2 => ProcessFault::GeneralProtection,
        3 => ProcessFault::InvalidOpcode,
        4 => ProcessFault::DivideByZero,
        6 => ProcessFault::Signal(-code),
        _ => ProcessFault::Unknown,
    }
}
