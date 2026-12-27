//! Native query is read-only and follows the owner across threads and exec.
use alloc::format;
use libdunit as sys;

const APP: &str = "/app/abi_test";
const STACK_BYTES: usize = 32 * 1024;
#[repr(align(16))]
struct Stack([u8; STACK_BYTES]);
static mut STACK: Stack = Stack([0; STACK_BYTES]);

fn fail(message: &str) -> ! {
    sys::println(&format!("[LAUNCH-STATE] FAIL {message}"));
    sys::exit(1)
}

fn expect(actual: isize, expected: isize, label: &str) {
    if actual != expected { fail(&format!("{label}: actual={actual} expected={expected}")); }
}

extern "C" fn thread(expected: usize) -> ! {
    let good = sys::get_pid() != sys::get_tid()
        && sys::process_launch_state_v1() == expected as isize;
    sys::thread_exit(if good { 0 } else { 1 });
}

fn check_owner(expected: usize) {
    expect(sys::process_launch_state_v1(), expected as isize, "owner launch state");
    expect(sys::abi_query(sys::ABI_QUERY_PROCESS_LAUNCH, 0), sys::EINVAL, "version zero");
    expect(sys::abi_query(sys::ABI_QUERY_PROCESS_LAUNCH, 2), sys::EINVAL, "unknown version");
    let top = unsafe { (core::ptr::addr_of_mut!(STACK.0) as *mut u8).add(STACK_BYTES) };
    let tid = sys::thread_create(thread, top, expected);
    if tid <= 0 { fail("thread create"); }
    let mut status = sys::WaitStatus::empty();
    for _ in 0..128 {
        let result = sys::thread_join(tid as u32, &mut status);
        if result == sys::EAGAIN { sys::yield_now(); continue; }
        expect(result, tid, "thread join");
        if !status.exited() || status.code != 0 { fail("thread owner mismatch"); }
        return;
    }
    fail("thread join budget");
}

fn wait_child(child: isize) {
    if child <= 0 { fail("spawn child"); }
    let mut status = sys::WaitStatus::empty();
    // Bound the wait by guest time, not an arbitrary number of scheduler
    // yields: real applications can legitimately block on a timer.
    for _ in 0..1000 {
        let r = sys::wait(child as u32, &mut status);
        if r == sys::EAGAIN { sys::sleep_ms(5); continue; }
        expect(r, child, "wait child");
        if !status.exited() || status.code != 0 { fail("child exit status"); }
        return;
    }
    fail("child wait budget");
}

// This fixture must be invoked directly from the legacy privileged terminal,
// not from an installed unprivileged shell.
pub fn run() -> ! {
    check_owner(sys::PROCESS_LAUNCH_DENIED);
    sys::println("[LAUNCH-STATE] privileged owner and thread denied");
    let child = sys::process::spawn_args(APP, &[APP,"--launch-child"]);
    wait_child(child);
    expect(sys::process_launch_state_v1(),sys::PROCESS_LAUNCH_DENIED as isize,"parent unchanged");
    sys::println("[LAUNCH-STATE] OK");
    sys::exit(0)
}

pub fn child() -> ! {
    check_owner(sys::PROCESS_LAUNCH_ORDINARY);
    sys::println("[LAUNCH-STATE] ordinary child and thread admitted");
    let result=sys::execve_v1(APP,b"/app/abi_test\0--launch-after-exec\0",2,0);
    fail(&format!("exec returned {result}"))
}

pub fn after_exec() -> ! {
    expect(sys::process_launch_state_v1(),sys::PROCESS_LAUNCH_ORDINARY as isize,"exec retained state");
    sys::println("[LAUNCH-STATE] exec retained ordinary state");
    sys::exit(0)
}


// External SDK witnesses use the same ordinary process launch path.
pub fn launch_external(path: &str) -> ! {
    expect(sys::process_launch_state_v1(),sys::PROCESS_LAUNCH_DENIED as isize,"privileged test launcher");
    if !path.starts_with('/') { fail("expected absolute fixture path"); }
    wait_child(sys::process::spawn_args(path,&[path]));
    sys::println("[LAUNCH-STATE] ordinary external child Exit0");
    sys::exit(0)
}
