//! Nonblocking raw terminal input for the scoped archive supervisor.
//! The existing foreground tree owns stdin; no user process receives the
//! physical keyboard, display or kernel-console mutation privileges.
use crate::{command::{ExecInput, ExecInputResult}, drivers::keyboard, process};
pub(crate) struct LiveTerminalInput;

impl ExecInput for LiveTerminalInput {
    fn collect_stdin(&mut self, pid: process::ProcessId) -> ExecInputResult {
        let Some(event) = keyboard::read_key_event() else { return ExecInputResult::Pending };
        if event.raw & 0x80 != 0 { return ExecInputResult::Pending }
        let bytes: &[u8] = if event.extended {
            match event.raw {
                0x48 => b"\x1b[A", 0x50 => b"\x1b[B", 0x4b => b"\x1b[D", 0x4d => b"\x1b[C",
                0x47 => b"\x1b[H", 0x4f => b"\x1b[F", 0x53 => b"\x1b[3~",
                _ => return ExecInputResult::Pending,
            }
        } else {
            let mut byte = [0];
            byte[0] = match event.raw {
                0x0e => 0x7f,
                0x01 => 0x1b,
                _ => match keyboard::scancode_to_char_with_modifiers(event.raw, event.modifiers) {
                    Some(ch) if ch.is_ascii() => {
                        let c = ch as u8;
                        if event.modifiers & 2 != 0 && c.is_ascii_alphabetic() { c.to_ascii_lowercase() - b'a' + 1 }
                        else { c }
                    }
                    _ => return ExecInputResult::Pending,
                }
            };
            return if process::provide_terminal_stdin(pid, &byte).is_ok() { ExecInputResult::Provided }
                else { ExecInputResult::Pending };
        };
        if process::provide_terminal_stdin(pid, bytes).is_ok() { ExecInputResult::Provided }
        else { ExecInputResult::Pending }
    }
}
