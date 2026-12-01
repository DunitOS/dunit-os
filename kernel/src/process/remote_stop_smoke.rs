//! Runs explicitly selected boot-test tasks without an AP scheduler.
use super::*;
use core::sync::atomic::AtomicU32;

struct ProbeSlot {
    pid: AtomicU64,
    completed: AtomicBool,
}

static PROBES: [ProbeSlot; crate::cpu::CPU_CAPACITY] = [const { ProbeSlot {
    pid: AtomicU64::new(0), completed: AtomicBool::new(false),
} }; crate::cpu::CPU_CAPACITY];

pub(crate) fn run_on_ap(cpu: u64) -> bool {
    if cpu == 0 {
        return false;
    }
    let slot = &PROBES[cpu as usize];
    let pid = slot.pid.swap(0, Ordering::AcqRel);
    if pid == 0 {
        return false;
    }
    // The diagnostic IPI acknowledged its APIC vector before entering here.
    // Enable ordinary interrupts so the AP can use the production return path.
    let previous_root = unsafe { crate::memory::vmm::active_root_frame() };
    crate::sync::enable_interrupts();
    let result = runner::run_ap_probe(ProcessId(pid));
    crate::sync::disable_interrupts();
    assert!(result.is_ok(), "remote CPL3 task did not stop cleanly");
    assert_eq!(unsafe { crate::memory::vmm::active_root_frame() }, previous_root);
    slot.completed.store(true, Ordering::Release);
    true
}

fn wait_until(message: &str, ready: impl Fn() -> bool) {
    let deadline = crate::clock::monotonic_ns().saturating_add(2_000_000_000);
    while !ready() {
        assert!(crate::clock::monotonic_ns() < deadline, "{message}");
        core::hint::spin_loop();
    }
}

fn map_code(task: &mut Process, program: &[u8]) -> usize {
    let code = task.map_anonymous(0, USER_PAGE_SIZE, true, false, false, true).unwrap();
    {
        let space = task.address_space().unwrap();
        let frame = space.translate_user_page(VirtualAddress(code)).unwrap().unwrap();
        let target = crate::memory::vmm::phys_to_virt(frame.as_usize()) as *mut u8;
        unsafe { core::ptr::copy_nonoverlapping(program.as_ptr(), target, program.len()) };
    }
    task.protect_range(code, USER_PAGE_SIZE, false, true, true).unwrap();
    code
}

fn launch(cpu: usize, pid: ProcessId, word: &AtomicU32) {
    extern "C" { fn hal_mp_irq_probe_cpu(cpu: u64) -> i32; }
    let slot = &PROBES[cpu];
    slot.completed.store(false, Ordering::Release);
    slot.pid.store(pid.0, Ordering::Release);
    assert_ne!(unsafe { hal_mp_irq_probe_cpu(cpu as u64) }, 0, "remote CPL3 test IPI");
    wait_until("AP did not reach CPL3", || word.load(Ordering::Acquire) == 1);
}

fn start(program: &[u8], call_target: Option<&[u8]>) -> (ProcessId, Arc<shared_vm::SharedBacking>, Option<usize>) {
    let pid = allocate_pid();
    let mut task = Process::new_user(pid).expect("remote CPL3 task");
    let code = map_code(&mut task, program);
    let target = call_target.map(|bytes| map_code(&mut task, bytes));
    let stack = task.map_anonymous(0, USER_PAGE_SIZE, true, false, false, true).unwrap();
    let (data, shared) = shared_vm::map_probe_page(&mut task);
    task.context.rip = code as u64;
    task.context.rsp = (stack + USER_PAGE_SIZE) as u64;
    task.context.rdi = data as u64;
    task.context.rsi = target.unwrap_or(0) as u64;
    task.context.rflags = 0x202;
    insert_process_record(pid, current_pid(), String::new(), ProcessState::Ready, true, false, Some(task));
    launch(1, pid, progress(&shared, 0));
    (pid, shared, target)
}

fn progress(backing: &shared_vm::SharedBacking, index: usize) -> &AtomicU32 {
    // The HHDM frame is aligned and remains owned for the reference lifetime.
    assert!(index < USER_PAGE_SIZE / core::mem::size_of::<AtomicU32>());
    let word = crate::memory::vmm::phys_to_virt(backing.frames()[0].as_usize());
    unsafe { &*(word as *const AtomicU32).add(index) }
}

fn stop_ap() {
    // mov dword [rdi], 1; pause; jmp pause
    let program = [0xc7, 0x07, 1, 0, 0, 0, 0xf3, 0x90, 0xeb, 0xfc];
    let (pid, shared, _) = start(&program, None);
    assert!(lifecycle::child_exit_snapshot(pid).unwrap().is_none());
    let generation = crate::cpu::reschedule::reserve_undelivered_for_probe(1);
    assert!(!crate::cpu::reschedule::acknowledged(1, generation));
    assert_eq!(kill_process(pid, 37), Err(ProcessError::NotRunnable));
    wait_until("CPL3 stop did not return through HAL", || PROBES[1].completed.load(Ordering::Acquire));
    assert!(crate::cpu::reschedule::acknowledged(1, generation));
    let exit = wait_for_child(pid).expect("remote exit published after cleanup");
    assert_eq!(exit.code, 37);
    assert_eq!(exit.kind, ProcessExitStatus::Exited(37).kind_code());
    assert!(!process_exists(pid));
    let pmm = crate::memory::pmm::get_pmm().unwrap();
    let available = pmm.available_memory();
    drop(shared);
    assert_eq!(pmm.available_memory(), available + USER_PAGE_SIZE);
    crate::memory::serial_write("[REMOTE-STOP] AP CPL3 IPI stop, root restore and wait publication OK\r\n");
}

fn revoke_execute_on_ap() {
    // Warm the call target, signal progress, wait for the BSP, then call again.
    // UD2 distinguishes a stale successful call from the expected page fault.
    let program = [
        0xff, 0xd6,                         // call rsi
        0xc7, 0x07, 1, 0, 0, 0,             // mov dword [rdi], 1
        0xf3, 0x90,                         // pause
        0x83, 0x3f, 2, 0x75, 0xf9,           // cmp dword [rdi], 2; jne pause
        0xff, 0xd6, 0x0f, 0x0b,             // call rsi; ud2
    ];
    let (pid, shared, target) = start(&program, Some(&[0xc3])); // ret
    let target = target.unwrap();
    with_process_mut(pid, |task| task.protect_range(target, USER_PAGE_SIZE, false, false, true))
        .expect("remote NX protection change");
    progress(&shared, 0).store(2, Ordering::Release);
    wait_until("AP execute fault did not return through HAL", || PROBES[1].completed.load(Ordering::Acquire));
    let exit = wait_for_child(pid).expect("remote fault published after cleanup");
    let expected = ProcessExitStatus::Fault(ProcessFault::PageFault);
    assert_eq!((exit.kind, exit.code), (expected.kind_code(), expected.exit_code()));
    crate::memory::serial_write("[REMOTE-VM] AP CPL3 executes RX then faults after remote NX change OK\r\n");
}

fn exit_with_ap_siblings(count: usize, round: usize, park_first: bool) {
    let pid = allocate_pid();
    let mut owner = Process::new_user(pid).unwrap();
    // mov edi, 47; xor eax, eax; syscall (Exit); ud2
    let exit = map_code(&mut owner, &[0xbf, 47, 0, 0, 0, 0x31, 0xc0, 0x0f, 0x05, 0x0f, 0x0b]);
    let spin = map_code(&mut owner, &[0xc7, 0x07, 1, 0, 0, 0, 0xf3, 0x90, 0xeb, 0xfc]);
    let sleep = park_first.then(|| map_code(&mut owner, &[
        0xc7, 0x07, 1, 0, 0, 0,            // mov dword [rdi], 1
        0xbf, 0x60, 0xea, 0, 0,           // mov edi, 60000
        0xb8, 19, 0, 0, 0,                // mov eax, Sleep
        0x0f, 0x05, 0x0f, 0x0b,           // syscall; ud2
    ]));
    let stack = owner.map_anonymous(0, (count + 1) * USER_PAGE_SIZE, true, false, false, true).unwrap();
    let (data, shared) = shared_vm::map_probe_page(&mut owner);
    owner.context.rip = exit as u64;
    owner.context.rsp = (stack + USER_PAGE_SIZE) as u64;
    owner.context.rflags = 0x202;
    let signals = owner.shared_signals.clone();
    let parent = current_pid();
    insert_process_record(pid, parent, String::new(), ProcessState::Ready, true, false, Some(owner));
    let mut tids = Vec::with_capacity(count);
    for cpu in 1..=count {
        let tid = allocate_pid();
        let word = data + cpu * core::mem::size_of::<AtomicU32>();
        let entry = if cpu == 1 { sleep.unwrap_or(spin) } else { spin };
        let mut thread = Process::new_user_thread(ThreadId(tid.0), entry as u64,
            (stack + (cpu + 1) * USER_PAGE_SIZE) as u64, word as u64);
        thread.shared_signals = signals.clone();
        let task = Arc::new(IrqSafeSpinLock::new(thread));
        process_table().push(ProcessRecord {
            pid: tid, owner: Some(pid), parent: None, thread_auto_reap: (cpu + round) % 2 == 0,
            state: ProcessState::Ready, status: None, has_run: false, waitable: false,
            path: String::new(), process: Some(task),
            execution: execution::State::default(), wait_generation: None,
        });
        tids.push(tid);
        launch(cpu, tid, progress(&shared, cpu));
        if park_first && cpu == 1 {
            wait_until("AP sibling did not finish Sleep handback", || PROBES[cpu].completed.load(Ordering::Acquire));
            assert!(is_pid_blocked(tid));
        }
    }
    assert!(lifecycle::child_exit_snapshot(pid).unwrap().is_none());
    let exit = enter_user_process(pid);
    assert!(matches!(exit, Ok(_) | Err(ProcessError::SchedulerUnavailable)));
    wait_until("owner exit did not stop its AP siblings", || {
        (1..=count).all(|cpu| PROBES[cpu].completed.load(Ordering::Acquire))
    });
    assert_eq!(enter_user_process(pid).expect("owner status after sibling cleanup").status.exit_code(), 47);
    assert_eq!(wait_for_child(pid).unwrap().code, 47);
    assert!(tids.iter().all(|&tid| registry::task(tid).is_err()));
    let stale = wait_queue::wake_matching(&WAIT_QUEUE, |entry| tids.contains(&entry.entity), 1, |_, _| {});
    assert_eq!(stale, 0, "group exit must unlink all wait generations");
    let pmm = crate::memory::pmm::get_pmm().unwrap();
    let available = pmm.available_memory();
    drop(shared);
    assert_eq!(pmm.available_memory(), available + USER_PAGE_SIZE);
}

fn migrate_to_bsp() {
    let program = [
        0xbb, 91, 0, 0, 0,                  // mov ebx, 91
        0x66, 0x0f, 0x6e, 0xc3,             // movd xmm0, ebx
        0xc7, 0x07, 1, 0, 0, 0,             // mov dword [rdi], 1
        0xf3, 0x90,                         // pause
        0x83, 0x3f, 2, 0x75, 0xf9,           // cmp dword [rdi], 2; jne pause
        0x66, 0x0f, 0x7e, 0xc7,             // movd edi, xmm0
        0x39, 0xfb, 0x75, 0x04,             // cmp ebx, edi; jne ud2
        0x31, 0xc0, 0x0f, 0x05, 0x0f, 0x0b, // xor eax, eax; syscall (Exit); ud2
    ];
    let (pid, shared, _) = start(&program, None);
    let generation = crate::cpu::reschedule::request(1).unwrap();
    wait_until("AP did not yield for migration", || PROBES[1].completed.load(Ordering::Acquire));
    assert!(crate::cpu::reschedule::acknowledged(1, generation));
    assert!(lifecycle::child_exit_snapshot(pid).unwrap().is_none());
    assert!(is_pid_runnable(pid));
    progress(&shared, 0).store(2, Ordering::Release);
    assert_eq!(enter_user_process(pid).expect("resume migrated task").status.exit_code(), 91);
    assert_eq!(wait_for_child(pid).unwrap().code, 91);
    let pmm = crate::memory::pmm::get_pmm().unwrap();
    let available = pmm.available_memory();
    drop(shared);
    assert_eq!(pmm.available_memory(), available + USER_PAGE_SIZE);
}

pub(crate) fn run() {
    extern "C" { fn hal_mp_count() -> u64; }
    let cpus = unsafe { hal_mp_count() } as usize;
    if cpus >= 2 {
        stop_ap();
        revoke_execute_on_ap();
        let participants = (cpus - 1).min(3);
        for round in 0..8 {
            exit_with_ap_siblings(participants, round, false);
        }
        crate::memory::serial_write("[REMOTE-GROUP] owner exit, AP sibling stop and shared backing retirement OK\r\n");
        if participants > 1 {
            crate::memory::serial_write("[REMOTE-GROUP] multiple live AP siblings stopped and retired OK\r\n");
        }
        for round in 0..4 {
            exit_with_ap_siblings(participants, round, true);
        }
        crate::memory::serial_write("[REMOTE-GROUP] owner exit cancelled a parked AP sibling and cleared its wait OK\r\n");
        for _ in 0..16 {
            migrate_to_bsp();
        }
        crate::memory::serial_write("[REMOTE-MIGRATION] AP handback, BSP GPR/SIMD resume and frame retirement OK\r\n");
    }
}
