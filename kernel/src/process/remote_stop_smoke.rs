//! Runs one specified boot-test task on AP 1 without an AP scheduler.
use super::*;
use core::sync::atomic::AtomicU32;

static PROBE_PID: AtomicU64 = AtomicU64::new(0);
static COMPLETED: AtomicBool = AtomicBool::new(false);

pub(crate) fn run_on_ap(cpu: u64) -> bool {
    if cpu != 1 {
        return false;
    }
    let pid = PROBE_PID.swap(0, Ordering::AcqRel);
    if pid == 0 {
        return false;
    }
    // The diagnostic IPI acknowledged its APIC vector before entering here.
    // Enable ordinary interrupts so the AP can use the production return path.
    let previous_root = unsafe { crate::memory::vmm::active_root_frame() };
    crate::sync::enable_interrupts();
    let result = runner::run_remote_stop_probe(ProcessId(pid));
    crate::sync::disable_interrupts();
    assert!(result.is_ok(), "remote CPL3 task did not stop cleanly");
    assert_eq!(unsafe { crate::memory::vmm::active_root_frame() }, previous_root);
    COMPLETED.store(true, Ordering::Release);
    true
}

fn wait_until(message: &str, ready: impl Fn() -> bool) {
    let deadline = crate::clock::monotonic_ns().saturating_add(2_000_000_000);
    while !ready() {
        assert!(crate::clock::monotonic_ns() < deadline, "{message}");
        core::hint::spin_loop();
    }
}

pub(crate) fn run() {
    extern "C" {
        fn hal_mp_count() -> u64;
        fn hal_mp_irq_probe() -> i32;
    }
    if unsafe { hal_mp_count() } < 2 {
        return;
    }
    let pid = allocate_pid();
    let mut task = Process::new_user(pid).expect("remote CPL3 task");
    let code = task.map_anonymous(0, USER_PAGE_SIZE, true, false, false, true).unwrap();
    let stack = task.map_anonymous(0, USER_PAGE_SIZE, true, false, false, true).unwrap();
    let (data, shared) = shared_vm::map_probe_page(&mut task);
    let progress = shared.frames()[0];

    // mov dword [rdi], 1; pause; jmp pause
    let program = [0xc7u8, 0x07, 1, 0, 0, 0, 0xf3, 0x90, 0xeb, 0xfc];
    {
        let space = task.address_space().unwrap();
        let frame = space.translate_user_page(VirtualAddress(code)).unwrap().unwrap();
        let target = crate::memory::vmm::phys_to_virt(frame.as_usize()) as *mut u8;
        unsafe { core::ptr::copy_nonoverlapping(program.as_ptr(), target, program.len()) };
    }
    task.protect_range(code, USER_PAGE_SIZE, false, true, true).unwrap();
    task.context.rip = code as u64;
    task.context.rsp = (stack + USER_PAGE_SIZE) as u64;
    task.context.rdi = data as u64;
    task.context.rflags = 0x202;
    insert_process_record(pid, current_pid(), String::new(), ProcessState::Ready, true, false, Some(task));
    PROBE_PID.store(pid.0, Ordering::Release);
    assert_ne!(unsafe { hal_mp_irq_probe() }, 0, "remote CPL3 test IPI");
    let word = crate::memory::vmm::phys_to_virt(progress.as_usize()) as *const AtomicU32;
    wait_until("AP did not reach CPL3", || unsafe { (*word).load(Ordering::Acquire) == 1 });
    assert!(lifecycle::child_exit_snapshot(pid).unwrap().is_none());
    let generation = crate::cpu::reschedule::reserve_undelivered_for_probe(1);
    assert!(!crate::cpu::reschedule::acknowledged(1, generation));
    assert_eq!(kill_process(pid, 37), Err(ProcessError::NotRunnable));
    wait_until("CPL3 stop did not return through HAL", || COMPLETED.load(Ordering::Acquire));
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
