//! Native admission checks; real HAL entry is covered by app/FPU/fault scenes.
use super::*;
use execution::Lease;

pub fn run_execution_ownership_smoke() -> bool {
    fn ready(pid: ProcessId) -> Result<(), ProcessError> {
        let mut process = Process::new_user(pid)?;
        process.map_anonymous(0, USER_PAGE_SIZE, true, false, false, true)?;
        process.context.rip = 0x200000;
        process.context.rsp = 0x7fffffffe000;
        insert_process_record(
            pid,
            None,
            String::from("[execution-admission]"),
            ProcessState::Ready,
            false,
            false,
            Some(process),
        );
        Ok(())
    }
    fn reserve(pid: ProcessId) -> Result<Lease, ProcessError> {
        with_task_record(pid, |_, record| Lease::reserve(pid, record))
    }
    fn check() -> Result<(), ProcessError> {
        let pid = allocate_pid();
        ready(pid)?;
        let mut lease = reserve(pid)?;
        if is_pid_runnable(pid) || reserve(pid).is_ok() {
            return Err(ProcessError::NotRunnable);
        }
        lease.start()?;
        if autoreap_process(pid, "active-execution-smoke") != Err(ProcessError::NotRunnable)
            || kill_process(pid, 19) != Ok(false)
            || !with_process_mut(pid, |p| Ok(p.address_space.is_some()))?
        {
            return Err(ProcessError::InvalidUserContext);
        }
        with_task_record(pid, |process, record| {
            process.state = ProcessState::Blocked;
            record.state = ProcessState::Blocked;
            record.wait_generation = Some(WAIT_QUEUE.lock().push(WaitEntry {
                entity: pid,
                key: WaitKey::Timer,
                deadline_ns: Some(0),
            }));
            Ok(())
        })?;
        // A producer wins the wake before the old CPU has completed return.
        wake_expired_waiters();
        if is_pid_runnable(pid) || reserve(pid).is_ok() {
            return Err(ProcessError::NotRunnable);
        }
        lease.returned();
        if is_pid_runnable(pid)
            || autoreap_process(pid, "return-execution-smoke") != Err(ProcessError::NotRunnable)
        {
            return Err(ProcessError::InvalidUserContext);
        }
        drop(lease);
        if !is_pid_runnable(pid) {
            return Err(ProcessError::NotRunnable);
        }
        let mut stale = reserve(pid)?;
        autoreap_process(pid, "reserved-execution-smoke")?;
        ready(pid)?; // same PID, new task Arc, and even the same first ticket
        let fresh = reserve(pid)?;
        if stale.start() != Err(ProcessError::ProcessNotPrepared) {
            return Err(ProcessError::InvalidUserContext);
        }
        drop(stale);
        if is_pid_runnable(pid) || reserve(pid).is_ok() {
            return Err(ProcessError::NotRunnable);
        }
        drop(fresh);
        if !is_pid_runnable(pid) {
            return Err(ProcessError::NotRunnable);
        }
        autoreap_process(pid, "execution-smoke-done")?;

        let retiring = allocate_pid();
        ready(retiring)?;
        if !is_pid_runnable(retiring) || kill_process(retiring, -9) != Ok(false) {
            return Err(ProcessError::InvalidUserContext);
        }
        // The scheduler chose this task before kill detached its address space.
        if !matches!(dispatch::prepare(retiring), Err(ProcessError::NotRunnable)) {
            return Err(ProcessError::InvalidUserContext);
        }
        autoreap_process(retiring, "retired-candidate-smoke-done")?;
        Ok(())
    }
    let result = check().map_err(|error| ("admission", error))
        .and_then(|_| finalization_smoke::check().map_err(|error| ("finalization", error)))
        .and_then(|_| check_group_cancel().map_err(|error| ("group_cancel", error)));
    if result.is_ok() {
        crate::memory::serial_write(
            "[TASK-EXECUTION] exclusive admission, return handoff and retirement gates OK\r\n",
        );
        true
    } else {
        let (stage, error) = result.unwrap_err();
        crate::memory::serial_write(&alloc::format!(
            "[TASK-EXECUTION] FAIL stage={} error={:?}\r\n", stage, error,
        ));
        false
    }
}

fn check_group_cancel() -> Result<(), ProcessError> {
    let owner = create_user_process_record(String::from("[group-cancel-owner]"), false, false)?;
    with_process_mut(owner, |process| {
        let entry = process.map_anonymous(0, USER_PAGE_SIZE, false, true, false, true)?;
        let stack = process.map_anonymous(0, USER_PAGE_SIZE, true, false, false, true)?;
        process.context.rip = entry as u64;
        process.context.rsp = (stack + USER_PAGE_SIZE) as u64;
        Ok(())
    })?;
    mark_process_prepared_as_ready(owner)?;

    let tid_ready = ProcessId(allocate_pid().0);
    let tid_blocked = ProcessId(allocate_pid().0);
    let tid_returned = allocate_pid();
    let unrelated = allocate_pid();
    for (tid, blocked) in [(tid_ready, false), (tid_blocked, true), (tid_returned, false)] {
        let mut thread = Process::new_user_thread(ThreadId(tid.0), 0x200000, 0x7fffffffe000, 0);
        thread.state = if blocked { ProcessState::Blocked } else { ProcessState::Ready };
        let wait_gen = blocked.then(|| {
            WAIT_QUEUE.lock().push(WaitEntry {
                entity: tid,
                key: WaitKey::Timer,
                deadline_ns: None,
            })
        });
        process_table().push(ProcessRecord {
            pid: tid,
            owner: Some(owner),
            thread_auto_reap: false,
            parent: None,
            state: thread.state,
            status: None,
            has_run: false,
            waitable: false,
            path: String::from("[thread-cancel-smoke]"),
            process: Some(Arc::new(SpinLock::new(thread))),
            execution: execution::State::default(),
            wait_generation: wait_gen,
        });
    }

    let mut unrelated_proc = Process::new_user(unrelated)?;
    unrelated_proc.state = ProcessState::Blocked;
    let unrelated_gen = WAIT_QUEUE.lock().push(WaitEntry {
        entity: unrelated,
        key: WaitKey::Timer,
        deadline_ns: None,
    });
    insert_process_record(
        unrelated,
        None,
        String::from("[unrelated-blocked]"),
        ProcessState::Blocked,
        false,
        false,
        Some(unrelated_proc),
    );
    with_task_record(unrelated, |_, record| {
        record.wait_generation = Some(unrelated_gen);
        Ok(())
    })?;

    let mut owner_lease = with_task_record(owner, |_, record| Lease::reserve(owner, record))?;
    owner_lease.start()?;
    let mut returned_lease = with_task_record(tid_returned, |_, record| Lease::reserve(tid_returned, record))?;
    returned_lease.start()?;
    with_task_record(tid_returned, |process, record| {
        process.state = ProcessState::Ready;
        record.state = ProcessState::Ready;
        Ok(())
    })?;
    returned_lease.returned();
    if kill_process(owner, -9) != Ok(false) {
        return Err(ProcessError::InvalidUserContext);
    }
    let ready_before = scheduler::ready_len();
    drop(returned_lease);
    if scheduler::ready_len() != ready_before + 1 {
        return Err(ProcessError::NotRunnable);
    }
    // The queued dispatcher must see cancellation before it can enter HAL.
    let mut cancelled_return = with_task_record(tid_returned, |_, record| Lease::reserve(tid_returned, record))?;
    if cancelled_return.start() != Err(ProcessError::NotRunnable) {
        return Err(ProcessError::InvalidUserContext);
    }
    drop(cancelled_return);

    // Blocked sibling must be woken cleanly while unrelated stays parked.
    let blocked_woke = with_task_record(tid_blocked, |_, record| {
        Ok(record.state == ProcessState::Ready && record.wait_generation.is_none())
    })?;
    let unrelated_still_blocked = with_task_record(unrelated, |_, record| {
        Ok(record.state == ProcessState::Blocked && record.wait_generation.is_some())
    })?;
    if !blocked_woke || !unrelated_still_blocked {
        return Err(ProcessError::InvalidUserContext);
    }

    // Cancelled sibling reserved before HAL return must finalize without re-enqueue.
    let mut thread_lease = with_task_record(tid_ready, |_, record| Lease::reserve(tid_ready, record))?;
    if thread_lease.start() != Err(ProcessError::NotRunnable) {
        return Err(ProcessError::InvalidUserContext);
    }
    let thread_exit = ProcessExit {
        pid: tid_ready,
        status: ProcessExitStatus::Exited(-9),
    };
    finalization::begin_dispatched(thread_exit, false)?;
    release_finished_thread(tid_ready, false)?;
    drop(thread_lease);
    if is_pid_runnable(tid_ready) {
        return Err(ProcessError::InvalidUserContext);
    }
    finalization::publish(thread_exit)?;

    owner_lease.returned();
    let owner_exit = ProcessExit {
        pid: owner,
        status: ProcessExitStatus::Exited(-9),
    };
    finalization::begin_dispatched(owner_exit, true)?;
    let (fds, vm) = with_process_mut(owner, |process| {
        Ok((process.take_fd_resources(), process.take_vm_resources()))
    })?;
    fds.release();
    // A stale registration may remain after its task was already readied.
    WAIT_QUEUE.lock().push(WaitEntry { entity: tid_returned, key: WaitKey::Timer, deadline_ns: None });
    cleanup_owned_threads(owner)?;
    if wait_queue::wake_matching(&WAIT_QUEUE, |entry| entry.entity == tid_returned, 1, |_, _| {}) != 0 {
        return Err(ProcessError::NotRunnable);
    }
    drop(vm);
    drop(owner_lease);
    finalization::publish(owner_exit)?;
    autoreap_process(owner, "group-cancel-owner-done")?;
    autoreap_process(unrelated, "group-cancel-unrelated-done")?;
    Ok(())
}
