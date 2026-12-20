#![no_std]
#![no_main]
#![feature(thread_local)]

extern crate alloc;

use core::panic::PanicInfo;
use core::sync::atomic::{AtomicU8, Ordering};
use libdunit as d;

const PROBE: &str = "/app/execve_test";
const DATA: &str = "/app/execve-data";
const ARG0: &[u8] = b"execve_test\0";
const SIGUSR1: usize = 10;
const SIGUSR2: usize = 12;
const MASK: u64 = 1 << (SIGUSR1 - 1);
static OLD_BSS: AtomicU8 = AtomicU8::new(0);
#[thread_local]
static mut TLS: u64 = 0x791b_2324_a899_7773;
const TLS_INIT: u64 = 0x791b_2324_a899_7773;
#[repr(align(16))]
struct Stack([u8; 8192]);
static mut THREAD_STACK: Stack = Stack([0; 8192]);
static mut SIGNAL_STACK: Stack = Stack([0; 8192]);

#[panic_handler]
fn panic(_: &PanicInfo) -> ! { fail("test panic") }

fn fail(reason: &str) -> ! {
    d::print("[EXECVE-V1] FAIL ");
    d::println(reason);
    d::exit(19)
}

fn require(condition: bool, reason: &str) {
    if !condition { fail(reason); }
}

fn fdctl(fd: usize, cmd: usize, arg: usize) -> isize {
    d::syscall3(d::SYSCALL_FCNTL, fd, cmd, arg)
}

fn pending() -> u64 {
    let mut mask = 0;
    require(d::syscall2(d::SYSCALL_SIG_PENDING, &mut mask as *mut u64 as usize, 8) == 0, "sigpending");
    mask
}

fn signal_mask(new: Option<&u64>) -> u64 {
    let mut old = 0;
    let new = new.map_or(0, |mask| mask as *const u64 as usize);
    require(d::syscall5(d::SYSCALL_SIG_PROC_MASK, 2, new, &mut old as *mut u64 as usize, 8, 0) == 0, "sigprocmask");
    old
}

fn action(sig: usize, new: Option<&[u64; 4]>) -> [u64; 4] {
    let mut old = [0; 4];
    let new = new.map_or(0, |action| action.as_ptr() as usize);
    require(d::syscall5(d::SYSCALL_SIG_ACTION, sig, new, old.as_mut_ptr() as usize, 8, 0) == 0, "sigaction");
    old
}

fn altstack(new: Option<&[u64; 3]>) -> [u64; 3] {
    let mut old = [0; 3];
    let new = new.map_or(0, |stack| stack.as_ptr() as usize);
    require(d::syscall2(d::SYSCALL_SIG_ALT_STACK, new, old.as_mut_ptr() as usize) == 0, "sigaltstack");
    old
}

extern "C" fn unused_handler(_: usize) { fail("blocked old handler executed") }
extern "C" fn unused_restorer() { fail("old restorer executed") }
extern "C" fn sibling(_: usize) -> ! { d::thread_exit(0) }

const WAIT_NS: u64 = 5_000_000_000;

fn wait_child(pid: u32, expected: i32) {
    use d::wait_set::{self, Event, Interest, EXITED};
    let token = u64::from(pid);
    let mut event = [Event::default()];
    // Wait with the normal level-triggered, monotonic deadline. A busy
    // WaitProcess/yield loop can exhaust iterations while another vCPU still
    // owns the child or is publishing its completed status.
    match wait_set::wait(&[Interest::process(pid, token)], &mut event, WAIT_NS) {
        Ok(1) => {
            let packed = (u64::from(d::WAIT_KIND_EXITED as u32) << 32)
                | u64::from(expected as u32);
            require(event[0].token == token && event[0].events == EXITED
                && event[0].data == packed, "child exit observation for original PID");
        }
        Ok(0) => fail("child exit timeout"),
        _ => fail("child exit wait-set"),
    }
    // Readiness does not consume the record. The original parent still has
    // to reap precisely its original child with precisely the expected status.
    let mut status = d::WaitStatus::empty();
    require(d::wait(pid, &mut status) == pid as isize && status.exited()
        && status.code == expected, "wrong exit status for original identity");
}

fn monotonic_ns() -> u64 {
    let mut time = [0u64; 2];
    let rc = d::syscall2(d::SYSCALL_CLOCK_GET_TIME, 1, time.as_mut_ptr() as usize);
    require(rc == 0 && time[1] < 1_000_000_000, "monotonic clock");
    time[0].checked_mul(1_000_000_000).and_then(|seconds| seconds.checked_add(time[1]))
        .unwrap_or_else(|| fail("monotonic clock overflow"))
}

fn join_sibling(tid: u32) {
    let deadline = monotonic_ns().checked_add(WAIT_NS)
        .unwrap_or_else(|| fail("join deadline overflow"));
    loop {
        let mut status = d::WaitStatus::empty();
        match d::thread_join(tid, &mut status) {
            value if value == tid as isize => {
                require(status.exited() && status.code == 0, "wrong sibling exit status");
                return;
            }
            d::EAGAIN => {
                require(monotonic_ns() < deadline, "sibling join timeout");
                require(d::syscall1(d::SYSCALL_SLEEP, 1) == 0, "sibling join sleep");
            }
            _ => fail("join original sibling"),
        }
    }
}

fn supervisor() -> ! {
    require(d::abi_query(d::ABI_QUERY_HAS_SYSCALL, d::SYSCALL_EXECVE) == 1, "ABI discovery");
    require(d::execve_v1(PROBE, ARG0, 1, 0) == d::EPERM, "console authority published");
    let child = d::process::spawn_args(PROBE, &["execve_test", "child"]);
    require(child > 0, "ordinary unprivileged SpawnArgs");
    wait_child(child as u32, 37);
    d::println("[EXECVE-V1] original parent waited for original PID");
    d::exit(0)
}

fn child() -> ! {
    require(d::get_pid() == d::get_tid(), "initial task is not main");
    require(d::chdir("/app") == 0, "setup cwd");
    let fd = d::open(DATA, d::OPEN_READ);
    require(fd >= 0, "open ordinary fd");
    let fd = fd as usize;
    let same = fdctl(fd, 4, 7);
    let flagged = fdctl(fd, 5, 9);
    require(same >= 7 && flagged >= 9, "install aliases");
    require(fdctl(fd, 3, 64) == 0, "shared status setup");
    let mut data = [0u8; 2];
    require(d::read(fd, &mut data) == 2 && &data == b"ab", "seed nonzero file position");

    let master = d::pty_create();
    require(master > 0, "PTY master setup");
    require(d::execve_v1(PROBE, ARG0, 1, 0) == d::EPERM, "PTY owner retained");
    require(d::pty_close(master as u32) == 0, "PTY master cleanup");

    let top = unsafe { core::ptr::addr_of_mut!(THREAD_STACK.0).cast::<u8>().add(8192) };
    let other = d::thread_create(sibling, top, 0);
    require(other > 0, "sibling setup");
    require(d::execve_v1(PROBE, ARG0, 1, 0) == d::EBUSY, "unjoined sibling accepted");
    join_sibling(other as u32);

    let caught = [unused_handler as *const () as u64, 0, unused_restorer as *const () as u64, 0];
    action(SIGUSR1, Some(&caught));
    action(SIGUSR2, Some(&[1, 0, 0, 0]));
    signal_mask(Some(&MASK));
    require(d::syscall2(d::SYSCALL_SIG_KILL, d::get_pid() as usize, SIGUSR1) == 0, "queue blocked signal");
    let stack = [unsafe { core::ptr::addr_of_mut!(SIGNAL_STACK.0) } as u64, 0, 8192];
    altstack(Some(&stack));
    require(pending() == MASK, "setup pending signal");
    OLD_BSS.store(78, Ordering::SeqCst);
    unsafe { TLS = 123; }

    require(d::execve_v1("/app/execve-absent", ARG0, 1, 0) == d::ENOENT, "absent image");
    require(d::execve_v1(DATA, ARG0, 1, 0) == d::ENOEXEC, "non-ELF");
    require(d::execve_v1("/app/execve-dynamic", ARG0, 1, 0) == d::EOPNOTSUPP, "dynamic image");
    require(d::execve_v1(PROBE, b"missing-nul", 1, 0) == d::EINVAL, "bad argv");
    require(d::execve_v1(PROBE, &[0; 17], 17, 0) == d::E2BIG, "argv bound");
    require(d::syscall6(d::SYSCALL_EXECVE, PROBE.as_ptr() as usize, PROBE.len(), 0, 1, 1, 0)
        == d::EFAULT, "unreadable argv");
    require(fdctl(flagged as usize, 0, 0) == 1 && OLD_BSS.load(Ordering::SeqCst) == 78
        && unsafe { TLS == 123 } && action(SIGUSR1, None)[0] == caught[0]
        && altstack(None)[0] == stack[0] && pending() == MASK, "failure changed task image");
    require(d::read(same as usize, &mut data) == 2 && &data == b"cd", "failure changed shared offset");
    d::println("[EXECVE-V1] failures preserved descriptors, signals and memory");

    let mut pipe = [0; 2];
    require(d::pipe(&mut pipe, 0) == 0 && d::write(pipe[1] as usize, b"x") == 1, "setup retained pipe");
    require(fdctl(pipe[1] as usize, 1, 1) == 0, "close pipe writer on success");
    let block = alloc::format!("execve_test\0verify\0{}\0{}\0{same}\0{flagged}\0{}\0{}\0\0DUNIT_EXEC=ok\0",
        d::get_pid(), fd, pipe[0], pipe[1]);
    let old_mxcsr = 0x3f80u32;
    unsafe { core::arch::asm!("ldmxcsr [{value}]", value = in(reg) &old_mxcsr, options(nostack)); }
    let returned = d::execve_v1("execve_test", block.as_bytes(), 9, 1);
    d::println(d::error_name(returned));
    fail("success returned to old caller")
}

fn verify(argc: usize, argv: d::RawArgv, envp: d::RawEnvp) -> ! {
    let arg = |i| unsafe { d::argv_get(argc, argv, i) }.unwrap_or_else(|| fail("missing argument"));
    let number = |i| arg(i).parse::<usize>().unwrap_or_else(|_| fail("numeric argument"));
    let mut mxcsr = 0u32;
    unsafe { core::arch::asm!("stmxcsr [{value}]", value = in(reg) &mut mxcsr, options(nostack)); }
    require(argc == 9 && arg(8).is_empty() && unsafe { d::env_get(envp, 0) } == Some("DUNIT_EXEC=ok")
        && unsafe { d::env_get(envp, 1) }.is_none(), "new argv/env layout");
    require(mxcsr == 0x1f80 && d::get_pid() as usize == number(2) && d::get_pid() == d::get_tid()
        && OLD_BSS.load(Ordering::SeqCst) == 0 && unsafe { TLS == TLS_INIT }, "PID/TID or fresh ELF BSS/TLS/FPU");
    let mut cwd = [0; 64];
    require(d::getcwd(&mut cwd) == 4 && &cwd[..4] == b"/app", "cwd changed");
    require(action(SIGUSR1, None) == [0; 4] && action(SIGUSR2, None) == [1, 0, 0, 0]
        && altstack(None) == [0, 2, 0] && pending() == MASK && signal_mask(None) == MASK,
        "success did not reset/retain selected signal state");
    let mut byte = [0];
    require(fdctl(number(5), 0, 0) == d::EBADF && fdctl(number(7), 0, 0) == d::EBADF
        && fdctl(number(3), 2, 0) & 64 != 0 && fdctl(number(4), 2, 0) & 64 != 0
        && d::read(number(3), &mut byte) == 1 && byte[0] == b'e'
        && d::read(number(4), &mut byte) == 1 && byte[0] == b'f'
        && d::read(number(6), &mut byte) == 1 && byte[0] == b'x'
        && d::read(number(6), &mut byte) == 0, "FD identity, position, flags, CLOEXEC or pipe EOF");
    d::println("[EXECVE-V1] same PID/cwd, fresh TLS/BSS/FPU, retained offsets and close-on-exec");
    d::exit(37)
}

#[no_mangle]
pub extern "C" fn _start(argc: usize, argv: d::RawArgv, envp: d::RawEnvp) -> ! {
    match unsafe { d::argv_get(argc, argv, 1) } {
        Some("child") => child(),
        Some("verify") => verify(argc, argv, envp),
        None => supervisor(),
        _ => fail("unknown test stage"),
    }
}
