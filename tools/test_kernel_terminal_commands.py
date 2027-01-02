#!/usr/bin/env python3
"""Exercise the actual kernel terminal dispatcher without accessing hardware."""
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
SHIMS = """
mod hal {
    #[derive(Clone, Copy, PartialEq, Eq)]
    pub(crate) enum InstalledRootMode { Default, Installed, Recovery, SessionV1 }
    thread_local! {
        pub(crate) static MODE: std::cell::Cell<InstalledRootMode> =
            const { std::cell::Cell::new(InstalledRootMode::Default) };
    }
    pub(crate) fn installed_root_mode() -> InstalledRootMode { MODE.with(|m| m.get()) }
}
mod power {
    pub fn poweroff() { panic!("host fixture cannot invoke poweroff"); }
    pub fn reboot() { panic!("host fixture cannot invoke reboot"); }
}
mod storage {
    pub mod installer {
        pub fn payload_size() -> usize { panic!("host fixture cannot inspect installer payload"); }
    }
}
mod audio {
    use super::ShellSink;
    pub fn run(_: &mut dyn ShellSink, _: &str) { panic!("host fixture cannot invoke audio"); }
}
#[derive(Default)]
struct Output(String);
impl ShellSink for Output {
    fn write_str(&mut self, text: &str) { self.0.push_str(text); }
}
macro_rules! logged {
    ($($name:ident),+) => {
        $(fn $name(out: &mut dyn ShellSink) { out.write_str(stringify!($name)); })+
    };
}
logged!(cmd_lspci, cmd_usb, cmd_usb_poll, cmd_touchpad, cmd_touchpad_poll,
        cmd_touchpad_snapshot, cmd_devs, cmd_blk, cmd_lsblk, cmd_ahci, cmd_uptime, cmd_free, cmd_wifi_report);
fn cmd_ps(_: &mut dyn ShellSink, _: bool) { panic!("unexpected ps"); }
macro_rules! raw_stub {
    ($($name:ident),+) => {
        $(fn $name(_: &mut dyn ShellSink, _: &str) { panic!("raw dispatch was not blocked"); })+
    };
}
raw_stub!(cmd_blkread, cmd_blkwrite, cmd_mkfs_dunit, cmd_mount_dunit, cmd_install_dunit);
fn handle_fs_command(_: &mut dyn ShellSink, _: &mut String, _: &str) -> bool { false }

#[test]
fn explicit_exec_is_the_only_launch_route() {
    let mut out = Output::default();
    let mut cwd = String::from("/tmp");
    for line in ["dufetch", "  dufetch  ", "calc 1", "kill 1", "killall dsh", "arbitrary-app"] {
        assert!(matches!(run_command(&mut out, &mut cwd, line), ShellOutcome::NotFound), "{line}");
        assert!(!run_terminal_diag(&mut out, line), "{line} unexpectedly accepted by diagnostics");
    }
    for (line, expected) in [
        ("exec /app/dufetch", "/app/dufetch"), ("exec ./native-app arg", "./native-app arg"),
    ] {
        assert!(matches!(
            run_command(&mut out, &mut cwd, line), ShellOutcome::Exec(args) if args == expected
        ), "{line}");
        assert!(!run_terminal_diag(&mut out, line), "{line}");
    }
    assert!(matches!(run_command(&mut out, &mut cwd, "clear"), ShellOutcome::Clear));
    assert!(matches!(run_command(&mut out, &mut cwd, "exit"), ShellOutcome::Exit));
    assert_eq!(cwd, "/tmp");
}

#[test]
fn discovery_lists_builtins_and_documents_the_explicit_path() {
    let mut out = Output::default();
    let mut cwd = String::from("/");
    assert!(matches!(run_command(&mut out, &mut cwd, "help"), ShellOutcome::Handled));
    assert!(out.0.contains("exec <path>"));
    for command in ["dufetch", "kill", "killall"] {
        assert!(!out.0.contains(command), "{command}");
        assert!(!COMMAND_NAMES.contains(&command), "{command}");
    }
    for command in ["exec", "cd", "exit", "lsblk", "wifi-report"] {
        assert!(COMMAND_NAMES.contains(&command), "{command}");
    }
    assert!(!COMMAND_NAMES.contains(&"fsck.dunit"));
}

#[test]
fn wifi_report_is_exact_read_only_diagnostic_in_every_mode() {
    use hal::InstalledRootMode::*;
    let mut cwd = String::from("/");
    for mode in [Default, Installed, Recovery, SessionV1] {
        hal::MODE.with(|current| current.set(mode));
        for line in ["wifi-report", "  wifi-report  "] {
            let mut out = Output::default();
            assert!(!terminal_diag_is_raw_disk(line));
            assert!(!terminal_diag_is_mutating(line));
            assert!(run_terminal_diag(&mut out, line));
            assert_eq!(out.0, "cmd_wifi_report");
            out.0.clear();
            assert!(matches!(run_command(&mut out, &mut cwd, line), ShellOutcome::Handled));
            assert_eq!(out.0, "cmd_wifi_report");
        }
        for line in ["wifi-report scan", "wifi-report 03:00.0", "wifi-report --raw", "wifi-report\tconnect"] {
            let mut out = Output::default();
            assert!(!run_terminal_diag(&mut out, line));
            assert!(out.0.is_empty());
            assert!(!terminal_diag_is_raw_disk(line));
            assert!(!terminal_diag_is_mutating(line));
            assert!(matches!(run_command(&mut out, &mut cwd, line), ShellOutcome::Handled));
            assert_eq!(out.0, "Usage: wifi-report\n");
        }
    }
}

#[test]
fn installed_and_recovery_raw_disk_guards_still_precede_dispatch() {
    use hal::InstalledRootMode::*;
    let mut cwd = String::from("/");
    for mode in [Installed, Recovery, SessionV1] {
        hal::MODE.with(|current| current.set(mode));
        for line in ["blkread test 0", "blkwrite test 0", "mkfs.dunit test",
                     "mount.dunit test", "install.dunit test"] {
            let mut out = Output::default();
            assert!(terminal_diag_is_raw_disk(line));
            assert_eq!(terminal_diag_is_mutating(line), !line.starts_with("blkread"));
            assert!(matches!(run_command(&mut out, &mut cwd, line), ShellOutcome::Handled));
            assert!(out.0.contains("Raw disk access requires a Live or default terminal"));
            out.0.clear();
            assert!(run_terminal_diag(&mut out, line));
            assert!(out.0.contains("Raw disk access requires a Live or default terminal"));
        }
    }
    for mode in [Default, Installed, Recovery, SessionV1] {
        hal::MODE.with(|current| current.set(mode));
        let mut out = Output::default();
        assert!(matches!(run_command(&mut out, &mut cwd, "lsblk"), ShellOutcome::Handled));
        assert_eq!(out.0, "cmd_lsblk");
        out.0.clear();
        assert!(run_terminal_diag(&mut out, "lsblk"));
        assert_eq!(out.0, "cmd_lsblk");
    }
}
"""


DSH_SHIMS = r"""
use std::cell::RefCell;
use std::sync::atomic::AtomicBool;
static AT_LINE_START:AtomicBool=AtomicBool::new(true);
thread_local! {static EVENTS:RefCell<Vec<String>>=RefCell::new(Vec::new());}
fn record(text:&str){EVENTS.with(|r|r.borrow_mut().push(text.to_owned()));}
fn out(text:&str){record(text);}
fn run_diag(text:&str){record(&format!("diag:{text}"));}
fn run_external(_: &str){panic!("diagnostic must not fall through to external command");}
fn cwd()->Result<String,&'static str>{panic!("unexpected cwd")}
fn builtin_paths(_: &str,_:fn(&str),_:bool){panic!("unexpected filesystem command")}
macro_rules! path_stub {($($n:ident),*)=>{$(fn $n(_: &str){panic!("unexpected path")})*};}
path_stub!(cmd_ls,cmd_cd,cmd_mkdir,cmd_touch,cmd_cat,cmd_rm,cmd_tree,cmd_uname,cmd_echo);
macro_rules! noarg_stub {($($n:ident),*)=>{$(fn $n(){panic!("unexpected command")})*};}
noarg_stub!(cmd_uptime,cmd_free,cmd_ps,cmd_top,cmd_touchpad_poll);
mod process{pub fn exit(_:i32)->!{panic!("unexpected process exit")}}
mod pbc_commands{pub fn available()->bool{false}pub fn should_dispatch(_: &str)->bool{false}pub fn command(_: &str){panic!("unexpected PBC")}}
#[test]
fn dsh_only_forwards_exact_report_and_rejects_arguments_locally(){
    for line in ["wifi-report","  wifi-report  ","wifi-report\t"] {EVENTS.with(|r|r.borrow_mut().clear());run(line);EVENTS.with(|r|assert_eq!(&*r.borrow(),&["diag:wifi-report"]));}
    for line in ["wifi-report scan","wifi-report --raw","wifi-report 03:00.0","wifi-report\tconnect"] {EVENTS.with(|r|r.borrow_mut().clear());run(line);EVENTS.with(|r|assert_eq!(&*r.borrow(),&["Usage: wifi-report\n"]));}
    EVENTS.with(|r|r.borrow_mut().clear());run("help");EVENTS.with(|r|assert!(r.borrow().iter().any(|v|v.contains("wifi-report"))));
}
"""


class KernelTerminalCommands(unittest.TestCase):
    def test_production_dispatch_and_diagnostic_boundary(self):
        shell = (ROOT / "kernel/src/shell.rs").read_text()
        # Compile these production items verbatim. Only device effects, the
        # filesystem dispatcher, and the boot-mode provider are stubbed.
        items = []
        for start, end in [
            ("pub const COMMAND_NAMES:", "];"),
            ("pub trait ShellSink", "\n}"),
            ("pub enum ShellOutcome", "\n}"),
        ]:
            first = shell.index(start)
            last = shell.index(end, first) + len(end)
            items.append(shell[first:last])
        items.append(shell[shell.index("fn cmd_help("):])
        with tempfile.TemporaryDirectory(prefix="dunit-kernel-terminal-") as directory:
            rust = Path(directory) / "dispatch.rs"
            rust.write_text("\n".join(items) + SHIMS)
            executable = rust.with_suffix("")
            subprocess.run(
                [os.environ.get("RUSTC", "rustc"), "--edition=2021", "--test",
                 str(rust), "-o", str(executable)], check=True,
            )
            subprocess.run([str(executable)], check=True, timeout=30)

    def test_dsh_wifi_report_dispatch_and_help(self):
        dsh = (ROOT / "userspace/system_apps/dsh/src/main.rs").read_text()
        selected = dsh[dsh.index("fn split_cmd("):dsh.index("fn run_external(")]
        with tempfile.TemporaryDirectory(prefix="dunit-dsh-wifi-report-") as directory:
            rust = Path(directory) / "dispatch.rs"
            rust.write_text(selected + DSH_SHIMS)
            executable = rust.with_suffix("")
            subprocess.run([os.environ.get("RUSTC", "rustc"), "--edition=2021", "--test", str(rust), "-o", str(executable)], check=True)
            subprocess.run([str(executable)], check=True, timeout=30)

    def test_wifi_report_bounded_reads_and_formatter(self):
        with tempfile.TemporaryDirectory(prefix="dunit-wifi-report-") as directory:
            executable = Path(directory) / "report"
            subprocess.run([os.environ.get("RUSTC", "rustc"), "--edition=2021", "--test", str(ROOT / "tools/test_wifi_report_host.rs"), "-o", str(executable)], check=True)
            subprocess.run([str(executable)], check=True, timeout=30)


if __name__ == "__main__":
    unittest.main()
