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
        cmd_touchpad_snapshot, cmd_devs, cmd_blk, cmd_lsblk, cmd_ahci, cmd_uptime, cmd_free);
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
    for command in ["exec", "cd", "exit", "lsblk"] {
        assert!(COMMAND_NAMES.contains(&command), "{command}");
    }
    assert!(!COMMAND_NAMES.contains(&"fsck.dunit"));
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


if __name__ == "__main__":
    unittest.main()
