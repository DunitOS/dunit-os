#![no_std]
#![no_main]

use core::panic::PanicInfo;
use core::sync::atomic::{AtomicU64, Ordering};

const STACK_BYTES: usize = 64 * 1024;
const SPIN: u64 = 40_000_000;
const JOIN_TIMEOUT_NS: u64 = 5_000_000_000;

#[repr(align(16))]
struct Stack([u8; STACK_BYTES]);
static mut STACK_A: Stack = Stack([0; STACK_BYTES]);
static mut STACK_B: Stack = Stack([0; STACK_BYTES]);
static mut STACK_C: Stack = Stack([0; STACK_BYTES]);
static mut STACK_D: Stack = Stack([0; STACK_BYTES]);
static OWNER: AtomicU64 = AtomicU64::new(0);
static SHARED: AtomicU64 = AtomicU64::new(0);
static QUICK_COUNT: AtomicU64 = AtomicU64::new(0);

#[panic_handler]
fn panic(_: &PanicInfo) -> ! { loop { core::hint::spin_loop(); } }

fn fail(message: &str) -> ! {
    libdunit::print("thread_test: FAIL ");
    libdunit::println(message);
    libdunit::exit(1)
}

extern "C" fn worker(arg: usize) -> ! {
    let pid = libdunit::get_pid() as u64;
    let tid = libdunit::get_tid() as u64;
    if pid != OWNER.load(Ordering::SeqCst) || tid == pid {
        libdunit::thread_exit(2);
    }
    let pattern = [arg as u8; 16];
    let mask: u32;
    unsafe {
        core::arch::asm!(
            "movdqu xmm0, [{pattern}]",
            "mov rcx, {count}",
            "xor rdx, rdx",
            "2: imul rdx, rdx, 33",
            "add rdx, rcx",
            "dec rcx",
            "jnz 2b",
            "pcmpeqb xmm0, [{pattern}]",
            "pmovmskb eax, xmm0",
            pattern = in(reg) pattern.as_ptr(), count = in(reg) SPIN,
            lateout("eax") mask, out("rcx") _, out("rdx") _, out("xmm0") _,
            options(nostack),
        );
    }
    if mask != 0xffff { libdunit::thread_exit(3); }
    SHARED.fetch_add(1, Ordering::SeqCst);
    libdunit::thread_exit(arg as i32);
}

extern "C" fn unjoined_worker(_: usize) -> ! {
    loop { core::hint::spin_loop(); }
}

extern "C" fn returns_without_exit(_: usize) {}

extern "C" fn quick_worker(arg: usize) -> ! {
    QUICK_COUNT.fetch_add(1, Ordering::SeqCst);
    libdunit::thread_exit(arg as i32);
}

extern "C" fn detached_worker(_: usize) -> ! {
    libdunit::syscall1(libdunit::SYSCALL_THREAD_EXIT, (1usize << 32) | 23);
    fail("detached exit returned");
}

fn fail_join(tid: u32, phase: &str, reason: &str) -> ! {
    libdunit::print("thread_test: FAIL join ");
    libdunit::print(reason);
    libdunit::print(" phase=");
    libdunit::print(phase);
    libdunit::print(" tid=");
    libdunit::print_usize(tid as usize);
    libdunit::println("");
    libdunit::exit(1)
}

fn join_monotonic_ns(tid: u32, phase: &str) -> u64 {
    let mut time = [0u64; 2];
    let rc = libdunit::syscall2(libdunit::SYSCALL_CLOCK_GET_TIME, 1, time.as_mut_ptr() as usize);
    if rc != 0 || time[1] >= 1_000_000_000 { fail_join(tid, phase, "clock"); }
    time[0].checked_mul(1_000_000_000).and_then(|seconds| seconds.checked_add(time[1]))
        .unwrap_or_else(|| fail_join(tid, phase, "clock overflow"))
}

fn join(tid: u32, expected: i32, phase: &str) {
    let deadline = join_monotonic_ns(tid, phase).checked_add(JOIN_TIMEOUT_NS)
        .unwrap_or_else(|| fail_join(tid, phase, "deadline overflow"));
    let mut status = libdunit::WaitStatus::empty();
    loop {
        let result = libdunit::thread_join(tid, &mut status);
        if result == tid as isize {
            if !status.exited() || status.code != expected { fail_join(tid, phase, "status"); }
            return;
        }
        if result != libdunit::EAGAIN { fail_join(tid, phase, "unexpected result"); }
        // A count of yields is not a time bound when a sibling owns another CPU.
        if join_monotonic_ns(tid, phase) >= deadline { fail_join(tid, phase, "timeout"); }
        if libdunit::syscall1(libdunit::SYSCALL_SLEEP, 1) != 0 { fail_join(tid, phase, "sleep"); }
    }
}

#[no_mangle]
pub extern "C" fn _start() -> ! {
    libdunit::println("thread_test: start");
    let pid = libdunit::get_pid();
    if libdunit::get_tid() != pid { fail("main TID"); }
    OWNER.store(pid as u64, Ordering::SeqCst);
    let top_a = unsafe { (core::ptr::addr_of_mut!(STACK_A.0) as *mut u8).add(STACK_BYTES) };
    let top_b = unsafe { (core::ptr::addr_of_mut!(STACK_B.0) as *mut u8).add(STACK_BYTES) };
    let a = libdunit::thread_create(worker, top_a, 0x5a);
    let b = libdunit::thread_create(worker, top_b, 0xa5);
    if a <= 0 || b <= 0 || a == b || a == pid as isize || b == pid as isize {
        fail("create");
    }
    join(a as u32, 0x5a, "xmm-a");
    join(b as u32, 0xa5, "xmm-b");
    if SHARED.load(Ordering::SeqCst) != 2 { fail("shared address space"); }
    if libdunit::thread_join(pid, &mut libdunit::WaitStatus::empty()) != libdunit::ECHILD {
        fail("join main thread");
    }
    let top_d = unsafe { (core::ptr::addr_of_mut!(STACK_D.0) as *mut u8).add(STACK_BYTES) };
    if libdunit::syscall3(libdunit::SYSCALL_THREAD_CREATE, 0, top_d as usize, 0) != libdunit::EFAULT {
        fail("unmapped entry");
    }
    if libdunit::syscall3(libdunit::SYSCALL_THREAD_CREATE, worker as *const () as usize, 0, 0) != libdunit::EINVAL {
        fail("unmapped stack");
    }
    let faulty = libdunit::syscall3(
        libdunit::SYSCALL_THREAD_CREATE, returns_without_exit as *const () as usize, top_d as usize, 0,
    );
    if faulty <= 0 { fail("fault thread create"); }
    let mut fault_status = libdunit::WaitStatus::empty();
    let mut fault_joined = false;
    for _ in 0..128 {
        let result = libdunit::thread_join(faulty as u32, &mut fault_status);
        if result == faulty { fault_joined = true; break; }
        if result != libdunit::EAGAIN { fail("fault thread join"); }
        let _ = libdunit::yield_now();
    }
    if !fault_joined || !fault_status.faulted() || fault_status.code != libdunit::EFAULT as i32 {
        fail("thread fault isolation");
    }
    for _ in 0..24 {
        let tid = libdunit::thread_create(quick_worker, top_a, 7);
        if tid <= 0 { fail("repeated create"); }
        join(tid as u32, 7, "repeat");
    }
    if QUICK_COUNT.load(Ordering::SeqCst) != 24 { fail("repeated lifecycle"); }
    let legacy_negative = libdunit::thread_create(quick_worker, top_a, (-7i32) as usize);
    if legacy_negative <= 0 { fail("negative exit create"); }
    join(legacy_negative as u32, -7, "legacy-negative");
    if libdunit::syscall1(libdunit::SYSCALL_THREAD_EXIT, 1usize << 32) != libdunit::EINVAL {
        fail("auto-reap main");
    }
    let detached = libdunit::thread_create(detached_worker, top_a, 0);
    if detached <= 0 { fail("detached create"); }
    let mut reaped = false;
    for _ in 0..128 {
        let result = libdunit::thread_join(detached as u32, &mut libdunit::WaitStatus::empty());
        if result == libdunit::ENOENT { reaped = true; break; }
        if result != libdunit::EAGAIN { fail("detached status retained"); }
        let _ = libdunit::yield_now();
    }
    if !reaped { fail("auto-reap timeout"); }
    libdunit::println("thread_test: legacy negative exit and detached auto-reap OK");
    let top_c = unsafe { (core::ptr::addr_of_mut!(STACK_C.0) as *mut u8).add(STACK_BYTES) };
    if libdunit::thread_create(unjoined_worker, top_c, 0) <= 0 { fail("orphan create"); }
    libdunit::println("thread_test: OK shared=2 xmm=isolated");
    libdunit::exit(0);
}
