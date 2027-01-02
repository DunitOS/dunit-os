use alloc::string::String;
use alloc::vec::Vec;

use crate::fs::vfs::{self, FileType, VfsError};
use crate::process::{self, ProcessError, ProcessExit, ProcessId, ProcessOutputSink};

pub enum ExecRunError {
    MissingPath,
    Vfs(String, VfsError),
    ProcessCreate,
    ElfLaunch,
    Interrupted,
    StdinUnsupported,
}

pub trait ExecInput {
    fn collect_stdin(&mut self, pid: ProcessId) -> ExecInputResult;
}

pub enum ExecInputResult {
    Provided,
    Pending,
    Interrupted,
    Unsupported,
}

pub struct NoExecInput;

impl ExecInput for NoExecInput {
    fn collect_stdin(&mut self, _pid: ProcessId) -> ExecInputResult {
        ExecInputResult::Unsupported
    }
}

/// Recovery console executes explicit paths. Command-name search belongs to
/// userspace shells and their configured environment, never the kernel.
pub fn resolve_exec_path(cwd: &str, path: &str) -> Result<String, VfsError> {
    if !path.contains('/') {
        return Err(VfsError::NotFound);
    }
    let normalized = vfs::normalize_path(path, cwd)?;
    let stat = vfs::stat_path(&normalized)?;
    if stat.file_type == FileType::Directory {
        return Err(VfsError::IsADirectory);
    }
    Ok(normalized)
}

pub fn read_vfs_file(cwd: &str, path: &str) -> Result<Vec<u8>, VfsError> {
    let file = vfs::open_kernel_file(cwd, path)?;
    let mut data = Vec::new();
    let mut buf = [0u8; 512];

    loop {
        let count = file.read(&mut buf)?;
        if count == 0 {
            return Ok(data);
        }
        // VFS bytes (including writable Data) may not be trusted or fit in RAM.
        data.try_reserve(count).map_err(|_| VfsError::IoError)?;
        data.extend_from_slice(&buf[..count]);
    }
}

pub fn parse_exec_argv(
    command_line: &str,
    cwd: &str,
) -> Result<(String, Vec<String>), ExecRunError> {
    if command_line.trim().is_empty() {
        return Err(ExecRunError::MissingPath);
    }

    let mut argv = Vec::new();
    for part in command_line.split_whitespace() {
        argv.push(String::from(part));
    }
    if argv.is_empty() {
        return Err(ExecRunError::MissingPath);
    }

    let requested = argv[0].clone();
    let normalized = match resolve_exec_path(cwd, &requested) {
        Ok(path) => path,
        Err(error) => {
            let mut shown = String::new();
            shown.push_str(&requested);
            return Err(ExecRunError::Vfs(shown, error));
        }
    };
    let argv0 = normalized
        .rsplit('/')
        .find(|part| !part.is_empty())
        .unwrap_or(requested.as_str());
    argv[0] = String::from(argv0);
    Ok((normalized, argv))
}

pub fn run_foreground_exec(
    cwd: &str,
    command_line: &str,
    sink: ProcessOutputSink,
    input: &mut impl ExecInput,
) -> Result<(String, ProcessExit), ExecRunError> {
    run_foreground(cwd, command_line, sink, input, None)
}

/// Only the kernel's initial supervisor launch uses archive bytes and
/// receives the bootstrap device-control handle.
pub(crate) fn run_boot_supervisor(
    path: &str,
    input: &mut impl ExecInput,
) -> Result<(String, ProcessExit), ExecRunError> {
    // Only the archive-based Live modes may launch this supervisor. The
    // volatile mode receives existing owner-bound network control, never
    // the default installer system-control privilege.
    if !crate::hal::installed_root_mode().uses_live_seat() {
        return Err(ExecRunError::Vfs(String::from(path), VfsError::PermissionDenied));
    }
    run_foreground("/", path, ProcessOutputSink::SerialOnly, input, Some(""))
}

/// The distinct, disk-independent Minimal path has no legacy seat access.
/// Only boot may load the initial executable from archive bytes with NetRoot.
pub(crate) fn run_live_terminal_supervisor(input: &mut impl ExecInput)
    -> Result<(String, ProcessExit), ExecRunError>
{
    const PATH: &str = "/app/init";
    if crate::hal::installed_root_mode() != crate::hal::InstalledRootMode::LiveTerminal {
        return Err(ExecRunError::Vfs(String::from(PATH), VfsError::PermissionDenied));
    }
    run_foreground("/", PATH, ProcessOutputSink::Terminal, input, Some("--live-terminal-v1"))
}

fn run_foreground(
    cwd: &str,
    command_line: &str,
    sink: ProcessOutputSink,
    input: &mut impl ExecInput,
    boot_mode: Option<&str>,
) -> Result<(String, ProcessExit), ExecRunError> {
    let boot_supervisor = boot_mode.is_some();
    let (normalized, argv) = if let Some(mode) = boot_mode {
        let name = command_line.rsplit('/').next().filter(|name| !name.is_empty())
            .ok_or(ExecRunError::MissingPath)?;
        let mut argv = alloc::vec![String::from(name)];
        if !mode.is_empty() { argv.push(String::from(mode)); }
        (String::from(command_line), argv)
    } else {
        parse_exec_argv(command_line, cwd)?
    };

    crate::serial_write("[EXEC] loading ");
    crate::serial_write(&normalized);
    crate::serial_write("\r\n");

    let owned;
    let data = if boot_supervisor {
        crate::initrd::get_initrd()
            .and_then(|initrd| initrd.entries().iter().find(|entry| entry.name == normalized))
            .ok_or_else(|| ExecRunError::Vfs(normalized.clone(), VfsError::NotFound))?
            .data
    } else {
        owned = read_vfs_file(cwd, &normalized)
            .map_err(|error| ExecRunError::Vfs(normalized.clone(), error))?;
        &owned
    };
    // The supervisor is archive-only. In either installed terminal mode,
    // VFS executables and their descendants never inherit system-control.
    let privileged = crate::hal::installed_root_mode() == crate::hal::InstalledRootMode::Default;
    let pid = process::create_user_process_record(normalized.clone(), true, privileged)
        .map_err(|_| ExecRunError::ProcessCreate)?;

    let prepared = if boot_supervisor {
        match process::bootstrap_net_root(pid) {
            Ok(handle) => {
                let env = alloc::format!("DUNIT_NET_ROOT={handle}");
                crate::elf::prepare_process_elf_env_suspended(pid, data, &argv, &[env.as_str()]).is_ok()
            }
            Err(_) => false,
        }
    } else {
        crate::elf::prepare_process_elf_env_suspended(pid, data, &argv, &[]).is_ok()
    };
    if !prepared {
        let _ = process::autoreap_process(pid, "exec-prepare-failed");
        return Err(ExecRunError::ElfLaunch);
    }

    let exit = run_prepared_foreground(pid, sink, input)?;
    crate::serial_write("[EXEC] ");
    crate::serial_write(&normalized);
    match exit.status {
        process::ProcessExitStatus::Exited(code) => {
            crate::serial_write(" returned code=");
            serial_write_i32(code);
        }
        process::ProcessExitStatus::Fault(fault) => {
            crate::serial_write(" killed by ");
            crate::serial_write(fault.reason());
        }
    }
    crate::serial_write("\r\n");

    if let Some(vfs) = vfs::get_vfs() {
        if vfs.open_file_count() == 0 {
            crate::serial_write("[PROCESS-RUN] VFS handles clean\r\n");
        } else {
            crate::serial_write("[PROCESS-RUN] VFS handles leaked\r\n");
        }
    }

    Ok((normalized, exit))
}

/// Dispatch an already prepared, suspended process with the common foreground
/// routing. The caller selected its executable and authority before this point.
pub(crate) fn run_prepared_foreground(
    pid: ProcessId,
    sink: ProcessOutputSink,
    input: &mut impl ExecInput,
) -> Result<ProcessExit, ExecRunError> {
    run_prepared_foreground_inner(pid, None, sink, input)
}

/// Private installed pair; no userspace spawn/parent override or seat grant.
pub(crate) fn run_prepared_installed_pair(parent: ProcessId, child: ProcessId) -> Result<ProcessExit, ExecRunError> {
    run_prepared_foreground_inner(parent, Some(child), ProcessOutputSink::SerialOnly, &mut NoExecInput)
}

fn run_prepared_foreground_inner(
    pid: ProcessId, child: Option<ProcessId>, sink: ProcessOutputSink, input: &mut impl ExecInput,
) -> Result<ProcessExit, ExecRunError> {
    crate::serial_write("[ELF-TEST] userspace app started\r\n");
    process::set_foreground_process(Some(pid), sink);
    let ready = match child {
        Some(child) => process::publish_installed_boot_pair(pid, child),
        None => process::mark_process_prepared_as_ready(pid),
    };
    if ready.is_err() {
        process::set_foreground_process(None, ProcessOutputSink::SerialOnly);
        if child.is_none() { let _ = process::autoreap_process(pid, "exec-publish-failed"); }
        return Err(ExecRunError::ElfLaunch);
    }
    let run_result = loop {
        match process::enter_user_process(pid) {
            Ok(exit) => break Ok(exit),
            Err(ProcessError::SchedulerUnavailable)
                if process::is_pid_waiting_for_dispatch(pid) =>
            {
                let mut pending = false;
                if let Some(waiting) = process::terminal_stdin_waiting_pid() {
                    // Only the foreground tree can request this input. A child
                    // may be waiting while its parent is blocked in waitpid.
                    match input.collect_stdin(waiting) {
                        ExecInputResult::Provided => {}
                        ExecInputResult::Pending => pending = true,
                        ExecInputResult::Interrupted => {
                            process::set_foreground_process(None, ProcessOutputSink::SerialOnly);
                            let _ = process::autoreap_process(pid, "exec-interrupted");
                            return Err(ExecRunError::Interrupted);
                        }
                        ExecInputResult::Unsupported => {
                            process::set_foreground_process(None, ProcessOutputSink::SerialOnly);
                            let _ = process::autoreap_process(pid, "exec-stdin-unsupported");
                            return Err(ExecRunError::StdinUnsupported);
                        }
                    }
                }
                process::scheduler::halt_if(|| {
                    process::is_pid_waiting_for_dispatch(pid)
                        && !process::foreground_has_exited(pid)
                        && (process::terminal_stdin_waiting_pid().is_none()
                            || (pending && !crate::drivers::keyboard::scancode_pending()))
                        && !process::scheduler::has_ready_tasks()
                });
            }
            Err(_) => break Err(ExecRunError::ElfLaunch),
        }
    };
    process::set_foreground_process(None, ProcessOutputSink::SerialOnly);

    run_result
}

/// Prove default-on preemption and SSE isolation with CPU-bound parent/child.
#[cfg(feature = "boot-smoke-tests")]
pub fn run_preemption_smoke() -> bool {
    crate::serial_write("[PREEMPT-TEST] START\r\n");

    process::reset_preemption_count();

    let mut input = NoExecInput;
    let result = run_foreground_exec(
        "/",
        "/app/preempt_test",
        ProcessOutputSink::SerialOnly,
        &mut input,
    );

    let preempts = process::preemption_count();

    let ok = match result {
        Ok((_, exit)) => {
            let _ = process::autoreap_process(exit.pid, "preempt-smoke");
            matches!(exit.status, process::ProcessExitStatus::Exited(0)) && preempts > 0
                && crate::hal::user_df_irq_observed()
        }
        Err(_) => false,
    };

    if ok {
        crate::serial_write("[DF-TEST] syscall+irq flags preserved\r\n");
        crate::serial_write("[PREEMPT-TEST] OK preempts=");
        serial_write_u32(preempts as u32);
        crate::serial_write("\r\n");
    } else {
        crate::serial_write("[PREEMPT-TEST] FAIL preempts=");
        serial_write_u32(preempts as u32);
        crate::serial_write("\r\n");
    }
    ok
}

#[cfg(feature = "boot-smoke-tests")]
pub fn run_thread_smoke() -> bool {
    crate::serial_write("[THREAD-TEST] START\r\n");
    process::reset_preemption_count();
    let mut input = NoExecInput;
    let result = run_foreground_exec(
        "/",
        "/app/thread_test",
        ProcessOutputSink::SerialOnly,
        &mut input,
    );
    let preempts = process::preemption_count();
    let ok = match result {
        Ok((_, exit)) => {
            let clean = process::thread_count_for_pid(exit.pid) == 0;
            let _ = process::autoreap_process(exit.pid, "thread-smoke");
            matches!(exit.status, process::ProcessExitStatus::Exited(0)) && clean && preempts > 0
        }
        Err(_) => false,
    };
    crate::serial_write(if ok {
        "[THREAD-TEST] OK preempts="
    } else {
        "[THREAD-TEST] FAIL preempts="
    });
    serial_write_u32(preempts as u32);
    crate::serial_write("\r\n");
    ok
}

#[cfg(feature = "boot-smoke-tests")]
pub fn run_wait_smoke() -> bool {
    crate::serial_write("[WAIT-TEST] START\r\n");
    let mut input = NoExecInput;
    let result = run_foreground_exec(
        "/",
        "/app/wait_test",
        ProcessOutputSink::SerialOnly,
        &mut input,
    );
    let ok = match result {
        Ok((_, exit)) => {
            let clean = process::thread_count_for_pid(exit.pid) == 0;
            let _ = process::autoreap_process(exit.pid, "wait-smoke");
            matches!(exit.status, process::ProcessExitStatus::Exited(0)) && clean
        }
        Err(_) => false,
    };
    crate::serial_write(if ok {
        "[WAIT-TEST] OK\r\n"
    } else {
        "[WAIT-TEST] FAIL\r\n"
    });
    ok
}

#[cfg(feature = "boot-smoke-tests")]
pub fn run_vm_smoke() -> bool {
    crate::serial_write("[VM-TEST] START\r\n");
    let mut input = NoExecInput;
    let result = run_foreground_exec(
        "/",
        "/app/vm_test",
        ProcessOutputSink::SerialOnly,
        &mut input,
    );
    let ok = match result {
        Ok((_, exit)) => {
            let _ = process::autoreap_process(exit.pid, "vm-smoke");
            matches!(exit.status, process::ProcessExitStatus::Exited(0))
        }
        Err(_) => false,
    };
    crate::serial_write(if ok {
        "[VM-TEST] OK\r\n"
    } else {
        "[VM-TEST] FAIL\r\n"
    });
    ok
}

#[cfg(feature = "boot-smoke-tests")]
pub fn run_tls_smoke() -> bool {
    crate::serial_write("[TLS-TEST] START\r\n");
    let mut input = NoExecInput;
    let result = run_foreground_exec(
        "/",
        "/app/tls_test",
        ProcessOutputSink::SerialOnly,
        &mut input,
    );
    let ok = match result {
        Ok((_, exit)) => {
            let _ = process::autoreap_process(exit.pid, "tls-smoke");
            matches!(exit.status, process::ProcessExitStatus::Exited(0))
        }
        Err(_) => false,
    };
    crate::serial_write(if ok {
        "[TLS-TEST] OK\r\n"
    } else {
        "[TLS-TEST] FAIL\r\n"
    });
    ok
}

/// Exercise the PTY endpoint end to end: `pty_test` (master) creates a pty,
/// `pty_spawn`s `pty_echo` (slave) on it, writes a line, and reads the echo back
/// off the master side — proving master↔slave stdin/stdout streaming works.
#[cfg(feature = "boot-smoke-tests")]
pub fn run_pty_smoke() -> bool {
    crate::serial_write("[PTY-TEST] START\r\n");
    let mut input = NoExecInput;
    let result = run_foreground_exec(
        "/",
        "/app/pty_test",
        ProcessOutputSink::SerialOnly,
        &mut input,
    );
    let ok = match result {
        Ok((_, exit)) => {
            let _ = process::autoreap_process(exit.pid, "pty-smoke");
            matches!(exit.status, process::ProcessExitStatus::Exited(0))
        }
        Err(_) => false,
    };
    crate::serial_write(if ok {
        "[PTY-TEST] OK\r\n"
    } else {
        "[PTY-TEST] FAIL\r\n"
    });
    ok
}

/// Exercise the GUI-terminal program path end to end: `dsh_calc_test` (master)
/// `pty_spawn`s `dsh` as its slave, drives the prompt to launch `calc` through
/// `dsh`'s `spawn_external` bridge, feeds an expression, and verifies BOTH that
/// dsh echoed the keystrokes back (its cooked line discipline — calc never
/// echoes) and that calc evaluated the result — proving a classic terminal-mode
/// program runs under the GUI terminal exactly as it does in kernel Terminal
/// Mode. The driver exits 0 only on a fully verified session.
#[cfg(feature = "boot-smoke-tests")]
pub fn run_dsh_calc_smoke() -> bool {
    crate::serial_write("[DSH-CALC-TEST] START\r\n");
    let mut input = NoExecInput;
    let result = run_foreground_exec(
        "/",
        "/app/dsh_calc_test",
        ProcessOutputSink::SerialOnly,
        &mut input,
    );
    let ok = match result {
        Ok((_, exit)) => {
            let _ = process::autoreap_process(exit.pid, "dsh-calc-smoke");
            matches!(exit.status, process::ProcessExitStatus::Exited(0))
        }
        Err(_) => false,
    };
    crate::serial_write(if ok {
        "[DSH-CALC-TEST] OK\r\n"
    } else {
        "[DSH-CALC-TEST] FAIL\r\n"
    });
    ok
}

/// Run the `fsck_dunit` userspace CLI against the live /persist mount and verify
/// it reports a Clean verdict (exit code 0). This proves the full
/// mechanism→tool path: the kernel `dunitfs::fsck` checker, the `sys_fsck`
/// syscall (73), the libdunit wrapper, and the CLI's report+exit-code mapping
/// all agree on an intact filesystem. The low-level recovery/degraded behaviour
/// is exercised separately by `dunitfs::smoke_self_test` (`[FSCK-TEST] ...`).
#[cfg(feature = "boot-smoke-tests")]
pub fn run_fsck_cli_smoke() -> bool {
    crate::serial_write("[FSCK-CLI-TEST] START\r\n");
    // The CLI runs fsck against a live Dunit partition; a diskless boot (e.g. the
    // plain terminal/GUI ISO with no attached disk) legitimately has none, so
    // sys_fsck would return ENOENT and the CLI would exit non-zero. Skip cleanly
    // in that case — consistent with the dunitfs and installer self-tests, which
    // also skip when there is no target — instead of reporting a false FAIL.
    if crate::fs::dunitfs::locate_dunit_partition().is_none() {
        crate::serial_write("[FSCK-CLI-TEST] skipped: no Dunit partition\r\n");
        return true;
    }
    let mut input = NoExecInput;
    let result = run_foreground_exec(
        "/",
        "/app/fsck_dunit",
        ProcessOutputSink::SerialOnly,
        &mut input,
    );
    let ok = match result {
        Ok((_, exit)) => {
            let _ = process::autoreap_process(exit.pid, "fsck-cli-smoke");
            matches!(exit.status, process::ProcessExitStatus::Exited(0))
        }
        Err(_) => false,
    };
    crate::serial_write(if ok {
        "[FSCK-CLI-TEST] OK\r\n"
    } else {
        "[FSCK-CLI-TEST] FAIL\r\n"
    });
    ok
}

fn serial_write_i32(value: i32) {
    if value < 0 {
        crate::serial_write("-");
        serial_write_u32(value.wrapping_neg() as u32);
    } else {
        serial_write_u32(value as u32);
    }
}

fn serial_write_u32(mut value: u32) {
    let mut buf = [0u8; 10];
    let mut index = buf.len();

    if value == 0 {
        crate::serial_write("0");
        return;
    }

    while value > 0 {
        index -= 1;
        buf[index] = b'0' + (value % 10) as u8;
        value /= 10;
    }

    for byte in &buf[index..] {
        let ch = [*byte];
        let s = unsafe { core::str::from_utf8_unchecked(&ch) };
        crate::serial_write(s);
    }
}
