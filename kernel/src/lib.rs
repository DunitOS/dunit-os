#![no_std]
#![feature(allocator_ext)]
#![cfg_attr(test, feature(custom_test_frameworks))]

extern crate alloc;

#[cfg(test)]
extern crate std;

mod acpi;
pub mod allocator;
pub mod command;
pub mod console_font;
pub mod clock;
pub mod cpu;
pub mod drivers;
pub mod elf;
pub mod entropy;
pub mod fs;
pub mod hal;
pub mod handle;
pub mod initrd;
pub mod input;
pub mod interrupts;
pub mod ipc;
pub mod memory;
mod byte_ring;
pub mod pipe;
pub mod wait_set;
pub mod power;
pub mod process;
pub mod pty;
pub mod serial;
pub mod shell;
pub mod storage;
pub mod sync;
pub mod syscall;
pub mod terminal;

#[cfg(not(test))]
use core::cell::UnsafeCell;
use core::panic::PanicInfo;

#[cfg(not(test))]
#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    unsafe {
        hal::hal_disable_interrupts();
    }

    serial::write_panic(info);

    loop {
        unsafe {
            core::arch::asm!("hlt", options(nomem, nostack));
        }
    }
}

#[repr(C)]
pub struct LimineFramebuffer {
    address: *mut u8,
    width: u64,
    height: u64,
    pitch: u64,
    bpp: u16,
    memory_model: u8,
    red_mask_size: u8,
    red_mask_shift: u8,
    green_mask_size: u8,
    green_mask_shift: u8,
    blue_mask_size: u8,
    blue_mask_shift: u8,
}

// Command history
/// Состояние оболочки терминала (ввод + история + cwd + буфер листинга). Раньше
/// десять `static mut`; теперь одна структура за `UnsafeCell`-newtype без
/// `static mut`. Всё это трогает только кооперативный путь оболочки на одном CPU.
struct ShellState {
    input_buffer: [u8; 256],
    input_len: usize,
    history_buffer: [[u8; 256]; 50],
    history_lens: [usize; 50],
    history_count: usize,
    history_position: isize,
    terminal_cwd: [u8; 256],
    terminal_cwd_len: usize,
}

struct ShellStateCell(UnsafeCell<ShellState>);
unsafe impl Sync for ShellStateCell {}

static SHELL: ShellStateCell = ShellStateCell(UnsafeCell::new(ShellState {
    input_buffer: [0; 256],
    input_len: 0,
    history_buffer: [[0; 256]; 50],
    history_lens: [0; 50],
    history_count: 0,
    history_position: -1,
    terminal_cwd: { let mut path = [0u8; 256]; path[0] = b'/'; path },
    terminal_cwd_len: 1,
}));

/// Tiny fixed-capacity string builder for honest, measured boot lines.
/// Avoids heap allocation on the early boot path.
pub(crate) struct FmtBuf {
    buf: [u8; 96],
    len: usize,
}

impl FmtBuf {
    pub(crate) fn new() -> Self {
        Self {
            buf: [0; 96],
            len: 0,
        }
    }

    pub(crate) fn push_str(&mut self, s: &str) {
        for &b in s.as_bytes() {
            if self.len < self.buf.len() {
                self.buf[self.len] = b;
                self.len += 1;
            }
        }
    }

    pub(crate) fn push_u64(&mut self, mut value: u64) {
        if value == 0 {
            self.push_str("0");
            return;
        }
        let mut digits = [0u8; 20];
        let mut idx = digits.len();
        while value > 0 {
            idx -= 1;
            digits[idx] = b'0' + (value % 10) as u8;
            value /= 10;
        }
        if let Ok(s) = core::str::from_utf8(&digits[idx..]) {
            self.push_str(s);
        }
    }

    pub(crate) fn as_str(&self) -> &str {
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }
}

pub(crate) use crate::serial::serial_write;

fn terminal_set_cwd(path: &str) {
    unsafe {
        let shell = &mut *SHELL.0.get();
        let bytes = path.as_bytes();
        let len = bytes.len().min(shell.terminal_cwd.len());
        shell.terminal_cwd[..len].copy_from_slice(&bytes[..len]);
        shell.terminal_cwd_len = len;
    }
}

fn terminal_cwd() -> &'static str {
    unsafe {
        let shell = &*SHELL.0.get();
        core::str::from_utf8(&shell.terminal_cwd[..shell.terminal_cwd_len]).unwrap_or("/")
    }
}

/// Resolve the kernel terminal's color theme from its own config file. The file
/// is the terminal's — distinct from `gui_terminal`'s — so each terminal can run
/// a DIFFERENT theme. We don't link a TOML parser into the kernel; a minimal
/// scan for `theme = "<name>"` is enough for this one key. The name is resolved
/// against the shared `term_theme` preset table (single source of truth), and a
/// missing file / unknown name falls back to the baseline.
fn load_terminal_theme() -> &'static term_theme::TermTheme {
    const PATH: &str = "/system/share/dwm/apps/kernel_terminal.toml";
    let data = match command::read_vfs_file("/", PATH) {
        Ok(d) => d,
        Err(_) => return term_theme::DEFAULT,
    };
    let text = core::str::from_utf8(&data).unwrap_or("");
    for raw in text.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if let Some(rest) = line.strip_prefix("theme") {
            if let Some(rest) = rest.trim_start().strip_prefix('=') {
                let val = rest.trim().trim_matches('"').trim_matches('\'');
                return term_theme::resolved_or_default(val);
            }
        }
    }
    term_theme::DEFAULT
}

struct TerminalInput<'a> {
    console: &'a mut terminal::Console,
}

impl command::ExecInput for TerminalInput<'_> {
    fn collect_stdin(&mut self, pid: process::ProcessId) -> command::ExecInputResult {
        if terminal_collect_foreground_input(self.console, pid) {
            command::ExecInputResult::Provided
        } else {
            command::ExecInputResult::Interrupted
        }
    }
}


fn terminal_exec(console: &mut terminal::Console, cwd: &str, command_line: &str) {
    let result = {
        let mut input = TerminalInput { console };
        command::run_foreground_exec(
            cwd,
            command_line,
            process::ProcessOutputSink::Terminal,
            &mut input,
        )
    };

    match result {
        Ok((normalized, exit)) => {
            // Surface a line only when something went wrong. A clean exit (0) is
            // the common case and needs no terminal noise; the exit code still
            // goes to the serial log ([EXEC] … returned code=…) for debugging.
            match exit.status {
                process::ProcessExitStatus::Exited(0) => {}
                process::ProcessExitStatus::Exited(code) => {
                    console.write_str("exec: ");
                    console.write_str(&normalized);
                    console.write_str(" exited ");
                    shell::write_i32(console, code);
                    console.write_str("\n");
                }
                process::ProcessExitStatus::Fault(fault) => {
                    console.write_str("exec: ");
                    console.write_str(&normalized);
                    console.write_str(" killed by ");
                    console.write_str(fault.reason());
                    console.write_str("\n");
                }
            }
            let _ = process::autoreap_process(exit.pid, "terminal-exec");
        }
        Err(command::ExecRunError::MissingPath) => console.write_str("exec: missing path\n"),
        Err(command::ExecRunError::Vfs(path, error)) => {
            console.write_str("exec: ");
            console.write_str(&path);
            console.write_str(" ");
            console.write_str(match error {
                fs::vfs::VfsError::NotFound => "not found",
                fs::vfs::VfsError::PermissionDenied => "permission denied",
                fs::vfs::VfsError::InvalidDescriptor => "invalid descriptor",
                fs::vfs::VfsError::AlreadyExists => "already exists",
                fs::vfs::VfsError::NotADirectory => "not a directory",
                fs::vfs::VfsError::IsADirectory => "is a directory",
                fs::vfs::VfsError::InvalidPath => "invalid path",
                fs::vfs::VfsError::Unsupported => "unsupported",
                fs::vfs::VfsError::IoError => "I/O error",
                fs::vfs::VfsError::DirectoryNotEmpty => "Directory not empty",
                fs::vfs::VfsError::FileTooBig => "file too large",
                fs::vfs::VfsError::InvalidInput => "invalid input",
                fs::vfs::VfsError::Busy => "device busy",
                fs::vfs::VfsError::WouldBlock => "operation would block",
                fs::vfs::VfsError::OutOfMemory => "out of memory",
                fs::vfs::VfsError::NoSpace => "no space left on device",
                fs::vfs::VfsError::BrokenPipe => "broken pipe",
            });
            console.write_str("\n");
        }
        Err(command::ExecRunError::ProcessCreate) => {
            console.write_str("exec: process create failed\n")
        }
        Err(command::ExecRunError::Interrupted) => console.write_str("exec: interrupted\n"),
        Err(command::ExecRunError::StdinUnsupported) => {
            console.write_str("exec: stdin unsupported\n")
        }
        Err(command::ExecRunError::ElfLaunch) => console.write_str("exec: ELF launch failed\n"),
    }
}

fn run_installed_session(
    session: storage::installed_session::InstalledSession,
    console: &mut terminal::Console,
) -> ! {
    let mut input = TerminalInput { console };
    match session.run(&mut input) {
        Ok(exit) => {
            let mut line = FmtBuf::new();
            line.push_str("[INSTALLED-SESSION] stopped pid=");
            line.push_u64(exit.pid.0);
            match exit.status {
                process::ProcessExitStatus::Exited(code) => {
                    line.push_str(" exit=");
                    if code < 0 {
                        line.push_str("-");
                    }
                    line.push_u64(u64::from(code.unsigned_abs()));
                }
                process::ProcessExitStatus::Fault(fault) => {
                    line.push_str(" fault=");
                    line.push_str(fault.reason());
                }
            }
            line.push_str("\r\n");
            serial_write(line.as_str());
        }
        Err(_) => serial_write("[INSTALLED-SESSION] unable to continue installed init\r\n"),
    }
    // A published disk session is never silently replaced by the rescue
    // namespace after its initial user process stops.
    console.write_str("Installed session stopped. Reboot to start again or select recovery.\n");
    loop {
        interrupts::service_deferred();
        unsafe { core::arch::asm!("hlt"); }
    }
}

fn terminal_collect_foreground_input(
    console: &mut terminal::Console,
    pid: process::ProcessId,
) -> bool {
    let mut input = [0u8; 256];
    let mut len = 0usize;

    loop {
        interrupts::service_deferred();
        let wheel_delta = input::take_mouse_scroll_delta();
        if wheel_delta != 0 {
            console.scroll_view(-wheel_delta * 3);
        }

        if let Some(event) = drivers::keyboard::read_key_event() {
            let scancode = event.raw;
            if (scancode & 0x80) != 0 {
                continue;
            }

            if event.modifiers & 2 != 0 && scancode == 0x2E {
                console.write_str("^C\n");
                return false;
            }

            if scancode == 0x0E {
                if len > 0 {
                    len -= 1;
                    console.draw_char('\x08');
                }
                continue;
            }

            if let Some(ch) =
                drivers::keyboard::scancode_to_char_with_modifiers(scancode, event.modifiers)
            {
                if ch == '\n' {
                    console.write_str("\n");
                    if len < input.len() {
                        input[len] = b'\n';
                        len += 1;
                    }
                    return process::provide_terminal_stdin(pid, &input[..len]).is_ok();
                }

                if ch == '\t' {
                    continue;
                }

                if len < input.len().saturating_sub(1) {
                    input[len] = ch as u8;
                    len += 1;
                    console.draw_char(ch);
                }
            }
        }

        unsafe {
            core::arch::asm!("pause");
        }
    }
}

/// Состояние раннего экранного лога (fb-указатель + текущая Y). Раньше два
/// `static mut`; теперь одна структура за `UnsafeCell`. Пишется/читается только
/// кооперативным путём загрузки на одном CPU.
struct ScreenLog {
    fb: Option<(*mut u32, usize)>,
    y: usize,
}

struct ScreenLogCell(UnsafeCell<ScreenLog>);
unsafe impl Sync for ScreenLogCell {}
static SCREEN_LOG: ScreenLogCell = ScreenLogCell(UnsafeCell::new(ScreenLog { fb: None, y: 10 }));
const BOOT_BACKGROUND_BMP: &[u8] = include_bytes!("../../assets/gui/boot_blur.bmp");
const BOOT_BACKGROUND_WIDTH: usize = 1024;
const BOOT_BACKGROUND_HEIGHT: usize = 768;
const BOOT_BACKGROUND_OFFSET: usize = 54;
const BOOT_BACKGROUND_STRIDE: usize = BOOT_BACKGROUND_WIDTH * 3;

fn draw_boot_background(fb_addr: *mut u32, width: usize, height: usize) {
    if BOOT_BACKGROUND_BMP.len()
        < BOOT_BACKGROUND_OFFSET + BOOT_BACKGROUND_STRIDE * BOOT_BACKGROUND_HEIGHT
    {
        return;
    }

    for y in 0..height {
        let src_y = y.saturating_mul(BOOT_BACKGROUND_HEIGHT) / height.max(1);
        let bmp_y = BOOT_BACKGROUND_HEIGHT
            .saturating_sub(1)
            .saturating_sub(src_y.min(BOOT_BACKGROUND_HEIGHT - 1));
        for x in 0..width {
            let src_x = x.saturating_mul(BOOT_BACKGROUND_WIDTH) / width.max(1);
            let offset = BOOT_BACKGROUND_OFFSET
                + bmp_y * BOOT_BACKGROUND_STRIDE
                + src_x.min(BOOT_BACKGROUND_WIDTH - 1) * 3;
            if offset + 2 >= BOOT_BACKGROUND_BMP.len() {
                continue;
            }

            let b = BOOT_BACKGROUND_BMP[offset] as u32;
            let g = BOOT_BACKGROUND_BMP[offset + 1] as u32;
            let r = BOOT_BACKGROUND_BMP[offset + 2] as u32;
            let shade = 58;
            unsafe {
                *fb_addr.add(y * width + x) =
                    ((r * shade / 100) << 16) | ((g * shade / 100) << 8) | (b * shade / 100);
            }
        }
    }
}

/// Shared 5x8 boot-console glyph table used by the early screen-log drawers.
/// One source of truth for `draw_text_direct` and `draw_colored_text`.
fn glyph_5x8(ch: u8) -> &'static [u8; 5] {
    match ch {
        b'A' => &[0x7C, 0x12, 0x11, 0x12, 0x7C],
        b'B' => &[0x7F, 0x49, 0x49, 0x49, 0x36],
        b'C' => &[0x3E, 0x41, 0x41, 0x41, 0x22],
        b'D' => &[0x7F, 0x41, 0x41, 0x22, 0x1C],
        b'E' => &[0x7F, 0x49, 0x49, 0x49, 0x41],
        b'F' => &[0x7F, 0x09, 0x09, 0x09, 0x01],
        b'G' => &[0x3E, 0x41, 0x49, 0x49, 0x7A],
        b'H' => &[0x7F, 0x08, 0x08, 0x08, 0x7F],
        b'I' => &[0x00, 0x41, 0x7F, 0x41, 0x00],
        b'K' => &[0x7F, 0x08, 0x14, 0x22, 0x41],
        b'L' => &[0x7F, 0x40, 0x40, 0x40, 0x40],
        b'M' => &[0x7F, 0x02, 0x0C, 0x02, 0x7F],
        b'N' => &[0x7F, 0x04, 0x08, 0x10, 0x7F],
        b'O' => &[0x3E, 0x41, 0x41, 0x41, 0x3E],
        b'P' => &[0x7F, 0x09, 0x09, 0x09, 0x06],
        b'R' => &[0x7F, 0x09, 0x19, 0x29, 0x46],
        b'S' => &[0x46, 0x49, 0x49, 0x49, 0x31],
        b'T' => &[0x01, 0x01, 0x7F, 0x01, 0x01],
        b'V' => &[0x1F, 0x20, 0x40, 0x20, 0x1F],
        b'W' => &[0x3F, 0x40, 0x38, 0x40, 0x3F],
        b'a' => &[0x20, 0x54, 0x54, 0x54, 0x78],
        b'b' => &[0x7F, 0x48, 0x44, 0x44, 0x38],
        b'c' => &[0x38, 0x44, 0x44, 0x44, 0x20],
        b'd' => &[0x38, 0x44, 0x44, 0x48, 0x7F],
        b'e' => &[0x38, 0x54, 0x54, 0x54, 0x18],
        b'f' => &[0x08, 0x7E, 0x09, 0x01, 0x02],
        b'g' => &[0x0C, 0x52, 0x52, 0x52, 0x3E],
        b'h' => &[0x7F, 0x08, 0x04, 0x04, 0x78],
        b'i' => &[0x00, 0x44, 0x7D, 0x40, 0x00],
        b'k' => &[0x7F, 0x10, 0x28, 0x44, 0x00],
        b'l' => &[0x00, 0x41, 0x7F, 0x40, 0x00],
        b'm' => &[0x7C, 0x04, 0x18, 0x04, 0x78],
        b'n' => &[0x7C, 0x08, 0x04, 0x04, 0x78],
        b'o' => &[0x38, 0x44, 0x44, 0x44, 0x38],
        b'p' => &[0x7C, 0x14, 0x14, 0x14, 0x08],
        b'r' => &[0x7C, 0x08, 0x04, 0x04, 0x08],
        b's' => &[0x48, 0x54, 0x54, 0x54, 0x20],
        b't' => &[0x04, 0x3F, 0x44, 0x40, 0x20],
        b'u' => &[0x3C, 0x40, 0x40, 0x20, 0x7C],
        b'v' => &[0x1C, 0x20, 0x40, 0x20, 0x1C],
        b'w' => &[0x3C, 0x40, 0x30, 0x40, 0x3C],
        b'y' => &[0x0C, 0x50, 0x50, 0x50, 0x3C],
        b'z' => &[0x44, 0x64, 0x54, 0x4C, 0x44],
        b'0' => &[0x3E, 0x51, 0x49, 0x45, 0x3E],
        b'1' => &[0x00, 0x42, 0x7F, 0x40, 0x00],
        b'2' => &[0x42, 0x61, 0x51, 0x49, 0x46],
        b'3' => &[0x21, 0x41, 0x45, 0x4B, 0x31],
        b'4' => &[0x18, 0x14, 0x12, 0x7F, 0x10],
        b'5' => &[0x27, 0x45, 0x45, 0x45, 0x39],
        b'6' => &[0x3C, 0x4A, 0x49, 0x49, 0x30],
        b'7' => &[0x01, 0x71, 0x09, 0x05, 0x03],
        b'8' => &[0x36, 0x49, 0x49, 0x49, 0x36],
        b'9' => &[0x06, 0x49, 0x49, 0x29, 0x1E],
        b' ' => &[0x00, 0x00, 0x00, 0x00, 0x00],
        b'-' => &[0x08, 0x08, 0x08, 0x08, 0x08],
        b'.' => &[0x00, 0x60, 0x60, 0x00, 0x00],
        b'[' => &[0x00, 0x7F, 0x41, 0x41, 0x00],
        b']' => &[0x00, 0x41, 0x41, 0x7F, 0x00],
        b':' => &[0x00, 0x36, 0x36, 0x00, 0x00],
        b'_' => &[0x40, 0x40, 0x40, 0x40, 0x40],
        b'/' => &[0x20, 0x10, 0x08, 0x04, 0x02],
        b'(' => &[0x00, 0x1C, 0x22, 0x41, 0x00],
        b')' => &[0x00, 0x41, 0x22, 0x1C, 0x00],
        b'x' => &[0x44, 0x28, 0x10, 0x28, 0x44],
        _ => &[0x00, 0x00, 0x00, 0x00, 0x00],
    }
}

/// Blit a single 5x8 glyph at pixel (x, y) in the given color. Shared blitter
/// for the boot-console text drawers.
fn blit_glyph_5x8(fb: *mut u32, width: usize, x: usize, y: usize, ch: u8, color: u32) {
    let glyph = glyph_5x8(ch);
    unsafe {
        for dx in 0..5 {
            let col = glyph[dx];
            for dy in 0..8 {
                if (col >> dy) & 1 == 1 {
                    let px = x + dx;
                    let py = y + dy;
                    if px < width {
                        *fb.add(py * width + px) = color;
                    }
                }
            }
        }
    }
}

fn draw_text_direct(fb_addr: *mut u32, width: usize, x: usize, y: usize, text: &str, color: u32) {
    let mut current_x = x;
    for ch in text.bytes() {
        blit_glyph_5x8(fb_addr, width, current_x, y, ch, color);
        current_x += 6;
    }
}

fn screen_log_early(fb_addr: *mut u32, width: usize, y: usize, text: &str) {
    serial_write(text);
    serial_write("\r\n");
    draw_text_direct(fb_addr, width, 10, y, text, 0x00ff00);
}

fn screen_log_internal(text: &str, is_error: bool) {
    serial_write(text);
    serial_write("\r\n");

    unsafe {
        let log = &mut *SCREEN_LOG.0.get();
        if let Some((fb_addr, width)) = log.fb {
            if log.y < 700 {
                if is_error {
                    draw_error_text(fb_addr, width, 10, log.y, text);
                } else {
                    draw_colored_text(fb_addr, width, 10, log.y, text);
                }
                log.y += 10;
            }
        }
    }
}

#[no_mangle]
pub extern "C" fn screen_log_c(text: *const u8, is_error: bool) {
    if text.is_null() {
        return;
    }
    unsafe {
        let mut len = 0;
        while *text.add(len) != 0 {
            len += 1;
        }
        if let Ok(s) = core::str::from_utf8(core::slice::from_raw_parts(text, len)) {
            screen_log_internal(s, is_error);
        }
    }
}

/// Report the *measured* context-switch capability instead of a hardcoded
/// caveat. Cooperative context switching (CPU-context save/restore driven by
/// `yield`/`wait`) is real and exercised by the userspace runtime; timer-driven
/// preemption is enabled for the UP runtime.
fn report_context_switch_state(screen_log: &impl Fn(&str, bool)) {
    screen_log(
        "[ OK ] Scheduler: cooperative context switch ready (save/restore + yield)",
        false,
    );
    if process::preemption_enabled() {
        screen_log(
            "[ OK ] Scheduler: timer preemption enabled (round-robin, FPU/SSE saved)",
            false,
        );
    } else {
        screen_log(
            "[ .. ] Scheduler: timer preemption off (cooperative only)",
            false,
        );
    }
}

/// Report the IPC subsystem's real startup state. Queues are created lazily per
/// target PID on first send, and shared memory is a prototype with no syscall
/// surface yet, so the log states the measured counts rather than claiming
/// queues and a shared-memory manager were pre-created.
fn report_ipc_state(screen_log: &impl Fn(&str, bool), stats: ipc::IpcStats) {
    let mut buf = FmtBuf::new();
    buf.push_str("[ OK ] IPC: byte message queues ready (");
    buf.push_u64(stats.queue_count);
    buf.push_str(" active, ");
    buf.push_u64(stats.queued_messages);
    buf.push_str(" queued)");
    screen_log(buf.as_str(), false);

    let mut buf = FmtBuf::new();
    buf.push_str("[ .. ] IPC: shared memory prototype (");
    buf.push_u64(stats.shared_regions);
    buf.push_str(" regions, no syscall surface yet)");
    screen_log(buf.as_str(), false);
}

fn report_initrd_state(
    screen_log: &impl Fn(&str, bool),
    result: Result<usize, initrd::LoadError>,
) {
    let mut buf = FmtBuf::new();
    match result {
        Ok(file_count) => {
            buf.push_str("[ OK ] Initrd: ");
            buf.push_u64(file_count as u64);
            buf.push_str(" file(s) loaded");
            screen_log(buf.as_str(), false);
        }
        Err(error) => {
            buf.push_str("[FAIL] Initrd: ");
            buf.push_str(error.message());
            screen_log(buf.as_str(), true);
        }
    }
}

#[no_mangle]
pub extern "C" fn kernel_main(
    fb_ptr: *const LimineFramebuffer,
    terminal_mode: i32,
    hhdm_offset: u64,
    installer_payload: *const u8,
    installer_payload_size: u64,
    bios_payload: *const u8,
    bios_payload_size: u64,
    initrd_payload: *const u8,
    initrd_payload_size: u64,
    boot_identity: *const storage::boot_disk::BootGptIdentity,
) -> ! {
    serial_write("[KERNEL] START\r\n");

    unsafe {
        storage::installer::set_payload(installer_payload, installer_payload_size as usize);
        storage::installer::set_bios_payload(bios_payload, bios_payload_size as usize);
    }
    initrd::set_module(initrd_payload, initrd_payload_size as usize);

    unsafe {
        cpu::init_fpu();
    }

    memory::vmm::set_hhdm_offset(hhdm_offset);

    let fb = unsafe { fb_ptr.as_ref() };
    let mut early_log_y = 10;

    if let Some(fb) = fb {
        let fb_addr = fb.address as *mut u32;
        let width = fb.width as usize;
        let height = fb.height as usize;

        draw_boot_background(fb_addr, width, height);

        screen_log_early(fb_addr, width, early_log_y, "[KERNEL] START");
        early_log_y += 10;

        screen_log_early(fb_addr, width, early_log_y, "[KERNEL] HHDM setup");
        early_log_y += 10;

        screen_log_early(fb_addr, width, early_log_y, "[KERNEL] framebuffer ready");
        early_log_y += 10;

        {
            let _interrupts = sync::InterruptGuard::new();
            unsafe {
                let log = &mut *SCREEN_LOG.0.get();
                log.fb = Some((fb_addr, width));
                log.y = early_log_y;
            }
            unsafe {
                assert!(drivers::display::init_boot(fb.address as usize, fb.width as u32,
                    fb.height as u32, fb.pitch as u32), "invalid boot framebuffer");
            }
            input::set_mouse_bounds(width, height);
        }
        screen_log_early(fb_addr, width, early_log_y, "[KERNEL] screen log ready");
    } else {
        serial_write("[KERNEL] framebuffer FAIL\r\n");
    }

    let screen_log = |text: &str, is_error: bool| {
        screen_log_internal(text, is_error);
    };

    serial_write("\r\n\r\n");
    serial_write("=== Dunit OS Boot Sequence ===\r\n\r\n");

    screen_log("[ .. ] Starting Dunit OS (Green Tea)", false);
    screen_log("[ .. ] Boot protocol: Limine v5.0", false);
    screen_log("[ OK ] Bootloader handoff complete", false);

    screen_log("[ .. ] Detecting hardware configuration", false);
    screen_log("[ OK ] CPU: x86_64 architecture detected", false);
    if let Some(fb) = fb {
        let mut buf = FmtBuf::new();
        buf.push_str("[ OK ] Framebuffer: ");
        buf.push_u64(fb.width);
        buf.push_str("x");
        buf.push_u64(fb.height);
        buf.push_str("x");
        buf.push_u64(fb.bpp as u64);
        buf.push_str(" initialized");
        screen_log(buf.as_str(), false);
    }

    screen_log("[ .. ] Initializing Hardware Abstraction Layer", false);
    screen_log("[ .. ] Setting up Global Descriptor Table", false);
    unsafe {
        serial_write("[HAL] START\r\n");
        screen_log("[ .. ] [HAL] START", false);
        hal::hal_init();
        serial_write("[HAL] OK\r\n");
        screen_log("[ OK ] [HAL] OK", false);
    }
    screen_log("[ OK ] GDT loaded", false);
    screen_log("[ .. ] Setting up Interrupt Descriptor Table", false);
    screen_log("[ OK ] IDT loaded with 256 entries", false);
    screen_log("[ OK ] Exception handlers registered", false);
    screen_log("[ OK ] Hardware Abstraction Layer ready", false);

    screen_log("[ .. ] Initializing memory management", false);
    screen_log("[ .. ] Starting Physical Memory Manager", false);
    serial_write("[KERNEL] memory START\r\n");
    if !memory::init() {
        panic!("memory initialization failed");
    }
    serial_write("[KERNEL] memory OK\r\n");
    {
        let (total, _free) = memory::pmm::stats_bytes();
        let mut buf = FmtBuf::new();
        buf.push_str("[ OK ] Physical memory: ");
        buf.push_u64(total / (1024 * 1024));
        buf.push_str(" MiB usable");
        screen_log(buf.as_str(), false);
    }
    screen_log("[ OK ] Memory management subsystem operational", false);

    process::init_current_kernel_process();
    cpu::prepare_multiprocessor();
    #[cfg(feature = "boot-smoke-tests")]
    process::run_process_address_space_smoke();

    if terminal_mode == 0 {
        screen_log("[ .. ] Initializing process management", false);
        screen_log("[ .. ] Creating process scheduler", false);
        serial_write("[PROC] Calling scheduler::init()...\r\n");
        process::scheduler::init();
        serial_write("[PROC] scheduler::init() returned\r\n");
        screen_log(
            "[ OK ] Scheduler: cooperative foundation initialized",
            false,
        );
        screen_log("[ OK ] Scheduler: PID ready queue initialized", false);
        report_context_switch_state(&screen_log);
        screen_log("[ OK ] Process management ready", false);

        screen_log("[ .. ] Initializing Inter-Process Communication", false);
        screen_log("[ .. ] Setting up message passing", false);
        serial_write("[IPC] Calling ipc::init()...\r\n");
        let ipc_stats = ipc::init();
        serial_write("[IPC] ipc::init() returned\r\n");
        report_ipc_state(&screen_log, ipc_stats);

        screen_log("[ .. ] Loading initial ramdisk", false);
        serial_write("[INITRD] Calling initrd::init()...\r\n");
        let initrd_files = initrd::init();
        serial_write("[INITRD] initrd::init() returned\r\n");
        report_initrd_state(&screen_log, initrd_files);

        screen_log("[ .. ] Initializing Virtual File System", false);
        screen_log("[ .. ] Mounting root filesystem", false);
        serial_write("[VFS] Calling vfs::init()...\r\n");
        match fs::vfs::init() {
            Ok(()) => {
                serial_write("[VFS] vfs::init() returned OK\r\n");
                screen_log("[ OK ] VFS: Root MemFS mounted at /", false);
                screen_log("[ OK ] Virtual filesystem ready", false);
            }
            Err(_) => {
                serial_write("[VFS] vfs::init() failed\r\n");
                screen_log("[FAIL] Virtual filesystem initialization failed", true);
            }
        }

        screen_log("[ .. ] Initializing input drivers", false);
        serial_write("[DRV] Calling drivers::init()...\r\n");
        drivers::init();
        serial_write("[DRV] drivers::init() returned\r\n");
        screen_log("[ OK ] Input drivers loaded", false);
    } else {
        screen_log("[ .. ] Terminal mode: Minimal initialization", false);

        screen_log("[ .. ] Initializing scheduler foundation", false);
        process::scheduler::init();
        screen_log("[ OK ] Scheduler: cooperative foundation initialized", false);
        report_context_switch_state(&screen_log);

        screen_log("[ .. ] Initializing IPC", false);
        let ipc_stats = ipc::init();
        report_ipc_state(&screen_log, ipc_stats);

        screen_log("[ .. ] Loading initial ramdisk", false);
        let initrd_files = initrd::init();
        report_initrd_state(&screen_log, initrd_files);

        screen_log("[ .. ] Initializing VFS", false);
        match fs::vfs::init() {
            Ok(()) => screen_log("[ OK ] VFS ready", false),
            Err(_) => screen_log("[FAIL] VFS initialization failed", true),
        }

        screen_log("[ .. ] Initializing input drivers", false);
        serial_write("[DRV] Calling drivers::init()...\r\n");
        drivers::init();
        serial_write("[DRV] drivers::init() returned\r\n");
        screen_log("[ OK ] Keyboard driver ready", false);
        screen_log("[ OK ] Mouse input driver ready", false);
    }

    #[cfg(feature = "boot-smoke-tests")]
    {
        process::run_shared_vm_lifetime_smoke();
        screen_log("[ .. ] Running process kernel stack smoke test", false);
        if process::run_process_kernel_stack_smoke() {
            screen_log("[ OK ] Process kernel stack smoke passed", false);
        } else {
            screen_log("[FAIL] Process kernel stack smoke failed", true);
        }

        screen_log("[ .. ] Running userspace syscall smoke test", false);
        if syscall::run_userspace_syscall_smoke() {
            screen_log("[ OK ] Userspace syscall smoke passed", false);
        } else {
            screen_log("[FAIL] Userspace syscall smoke failed", true);
        }

        screen_log("[ .. ] Running FS mutation smoke test", false);
        if fs::vfs::run_fs_mutation_smoke() && process::run_resource_cleanup_smoke()
            && process::run_dispatch_pin_smoke() && process::run_registry_ownership_smoke()
            && process::run_execution_ownership_smoke() && process::run_parking_smoke()
            && ipc::run_ipc_lock_smoke() {
            screen_log("[ OK ] FS mutation smoke passed", false);
        } else {
            screen_log("[FAIL] FS mutation smoke failed", true);
        }
    }

    screen_log("[ .. ] Configuring interrupt handlers", false);

    power::init_reset_register();
    clock::init_pit();
    entropy::init();
    screen_log(if clock::is_high_resolution() {"[ OK ] Clocksource: HPET; timer events: PIT 100 Hz"} else {"[ OK ] Clocksource: PIT fallback (100 Hz)"}, false);

    #[cfg(feature = "boot-smoke-tests")]
    let mask_pit = unsafe {
        extern "C" {
            fn hal_bsp_pit_irq_masked() -> i32;
        }
        hal_bsp_pit_irq_masked() != 0
    };
    #[cfg(not(feature = "boot-smoke-tests"))]
    let mask_pit = false;

    unsafe {
        // Keep the PIT hardware running. The diagnostic masks only its IRQ0.
        hal::hal_outb(0x21, if mask_pit { 0xF9 } else { 0xF8 });
        hal::hal_outb(0xA1, 0xEF);
    }
    if mask_pit {
        serial_write("[CLOCK-PROBE] PIT IRQ0 masked for BSP LAPIC watchdog\r\n");
        screen_log("[ OK ] IRQ 0: PIT masked for timer smoke test", false);
    } else {
        serial_write(if terminal_mode == 0 {
            "[IRQ] GUI: IRQ0 PIT, IRQ1 keyboard, IRQ12 mouse enabled\r\n"
        } else {
            "[IRQ] Terminal: IRQ0 PIT, IRQ1 keyboard, IRQ12 mouse enabled\r\n"
        });
        screen_log("[ OK ] IRQ 0: PIT timer enabled (~100 Hz)", false);
    }
    screen_log("[ OK ] IRQ 1: Keyboard interrupt enabled", false);
    screen_log(if terminal_mode == 0 {
        "[ OK ] IRQ 12: PS/2 mouse interrupt enabled"
    } else {
        "[ OK ] IRQ 12: PS/2 mouse wheel interrupt enabled"
    }, false);
    screen_log("[ OK ] Hardware interrupts configured", false);

    // The HAL boot stack stays live, and the compiler may use SSE to copy the
    // UUID record. Read it only after the BSP enables the FPU/SSE above.
    let boot_identity = unsafe { boot_identity.as_ref().copied() };
    let installed_session = drivers::init_persistent_storage(boot_identity, fb.is_some());
    cpu::start_multiprocessor();
    drivers::probe_wifi_firmware();
    #[cfg(feature = "boot-smoke-tests")]
    clock::run_clock_probe();
    #[cfg(feature = "boot-smoke-tests")]
    assert!(memory::pmm::run_concurrent_smoke(), "concurrent PMM allocation/reclaim");
    #[cfg(feature = "boot-smoke-tests")]
    fs::page_cache::verify_heap_reclaim_with_busy_cache();
    #[cfg(feature = "boot-smoke-tests")]
    assert!(memory::run_tlb_smoke(), "cross-CPU mapping invalidation and reclaim");
    #[cfg(feature = "boot-smoke-tests")]
    process::remote_stop_smoke::run();
    #[cfg(feature = "boot-smoke-tests")]
    assert!(drivers::net::run_packet_smoke(), "E1000 packet DMA diagnostic");
    #[cfg(feature = "boot-smoke-tests")]
    unsafe {
        extern "C" { fn hal_network_irq_test_enabled() -> i32; }
        if hal_network_irq_test_enabled() != 0 {
            assert!(drivers::net::run_external_smoke(), "E1000 external IRQ diagnostic");
        }
    }

    #[cfg(feature = "boot-smoke-tests")]
    {
        // Default-on preemption and SSE proof (M1). IRQ0 must be live.
        screen_log("[ .. ] Running timer preemption smoke test", false);
        if command::run_preemption_smoke() {
            screen_log("[ OK ] Timer preemption smoke passed", false);
        } else {
            screen_log("[FAIL] Timer preemption smoke failed", true);
        }
        screen_log("[ .. ] Running thread smoke test", false);
        if command::run_thread_smoke() {
            screen_log("[ OK ] Thread smoke passed", false);
        } else {
            screen_log("[FAIL] Thread smoke failed", true);
        }
        screen_log("[ .. ] Running wait queue smoke test", false);
        if command::run_wait_smoke() {
            screen_log("[ OK ] Wait queue smoke passed", false);
        } else {
            screen_log("[FAIL] Wait queue smoke failed", true);
        }
        screen_log("[ .. ] Running VM mapping smoke test", false);
        if command::run_vm_smoke() {
            screen_log("[ OK ] VM mapping smoke passed", false);
        } else {
            screen_log("[FAIL] VM mapping smoke failed", true);
        }
        screen_log("[ .. ] Running TLS ABI smoke test", false);
        if command::run_tls_smoke() {
            screen_log("[ OK ] TLS ABI smoke passed", false);
        } else {
            screen_log("[FAIL] TLS ABI smoke failed", true);
        }
        elf::run_handoff_smoke();
        screen_log("[ .. ] Running PTY endpoint smoke test", false);
        if command::run_pty_smoke() {
            screen_log("[ OK ] PTY endpoint smoke passed", false);
        } else {
            screen_log("[FAIL] PTY endpoint smoke failed", true);
        }
        screen_log("[ .. ] Running dsh/calc terminal-program smoke test", false);
        if command::run_dsh_calc_smoke() {
            screen_log("[ OK ] dsh/calc terminal-program smoke passed", false);
        } else {
            screen_log("[FAIL] dsh/calc terminal-program smoke failed", true);
        }
        screen_log("[ .. ] Running fsck.dunit CLI smoke test", false);
        if command::run_fsck_cli_smoke() {
            screen_log("[ OK ] fsck.dunit CLI smoke passed", false);
        } else {
            screen_log("[FAIL] fsck.dunit CLI smoke failed", true);
        }
    }

    cpu::enable_application_dispatch();
    screen_log("[ OK ] System initialization complete", false);
    screen_log("[ OK ] Dunit OS (Green Tea) ready", false);

    serial_write("[KERNEL] OK\r\n");
    serial_write("[KERNEL] mode select START\r\n");

    if terminal_mode != 0 {
        serial_write("[BOOT] Starting terminal mode\r\n");
        screen_log("[ .. ] Starting terminal mode", false);

        let fb_for_terminal = unsafe { fb_ptr.as_ref() };
        screen_log("[ OK ] Framebuffer reference obtained", false);

        if fb_for_terminal.is_some() {
            screen_log("[ .. ] Calling terminal::init()", false);
            terminal::init();
            screen_log("[ OK ] terminal::init() returned", false);

            screen_log("[ .. ] Getting console instance", false);
            if let Some(mut console) = terminal::console() {
                screen_log("[ OK ] Console instance obtained", false);

                if let Some(session) = installed_session {
                    console.clear_top_area(48);
                    serial_write("[TERM-007] Starting main loop\r\n");
                    run_installed_session(session, &mut console);
                }

                // Apply the configured kernel-terminal color theme BEFORE the
                // first paint, so the banner comes up already themed. Presets
                // come from the shared `term_theme` table (same source gui_
                // terminal uses); the active name is policy read from config, so
                // the two terminals can run DIFFERENT themes. Unknown/missing =>
                // baseline (set_theme also repaints the whole screen to the bg).
                let theme = load_terminal_theme();
                console.set_theme(theme);
                serial_write(&alloc::format!(
                    "terminal: theme={} fg={:#08X} bg={:#08X}\r\n",
                    theme.name,
                    theme.fg & 0x00FF_FFFF,
                    theme.bg & 0x00FF_FFFF,
                ));

                console.clear_top_area(48);

                console.write_str("Dunit OS 1.0.0 (Green Tea) tty1\n");
                console.write_str("\n");
                console.write_str("kernel terminal user: root\n");
                console.write_str("login records: unavailable\n");
                terminal_set_cwd("/");
                console.write_str("root@dunit:~# ");
                console.draw_cursor(true);

                unsafe {
                    let shell = &mut *SHELL.0.get();
                    shell.input_len = 0;

                    for _ in 0..16 {
                        let status: u8;
                        core::arch::asm!("in al, dx", out("al") status, in("dx") 0x64u16, options(nomem, nostack));
                        if (status & 0x01) != 0 {
                            let _: u8;
                            core::arch::asm!("in al, dx", out("al") _, in("dx") 0x60u16, options(nomem, nostack));
                        }
                    }
                }

                serial_write("[TERM-007] Starting main loop\r\n");

                loop {
                    interrupts::service_deferred();
                    let wheel_delta = input::take_mouse_scroll_delta();
                    if wheel_delta != 0 {
                        console.scroll_view(-wheel_delta * 3);
                    }

                    if let Some(event) = drivers::keyboard::read_key_event() {
                        let scancode = event.raw;
                        unsafe {
                            let shell = &mut *SHELL.0.get();
                            if scancode & 0x80 == 0 {
                                // Check for arrow keys first
                                if let Some(special_key) =
                                    drivers::keyboard::scancode_to_special_key(scancode)
                                {
                                    match special_key {
                                        drivers::keyboard::SpecialKey::UpArrow => {
                                            // Navigate up in history
                                            if shell.history_count > 0 {
                                                if shell.history_position == -1 {
                                                    shell.history_position =
                                                        shell.history_count as isize - 1;
                                                } else if shell.history_position > 0 {
                                                    shell.history_position -= 1;
                                                }

                                                // Clear current input
                                                for _ in 0..shell.input_len {
                                                    console.draw_char('\x08');
                                                }

                                                // Load command from history
                                                let hist_idx = shell.history_position as usize;
                                                shell.input_len = shell.history_lens[hist_idx];
                                                for i in 0..shell.input_len {
                                                    shell.input_buffer[i] =
                                                        shell.history_buffer[hist_idx][i];
                                                }

                                                // Display the command
                                                let cmd = core::str::from_utf8(
                                                    &shell.input_buffer[..shell.input_len],
                                                )
                                                .unwrap_or("");
                                                console.write_str(cmd);
                                            }
                                        }
                                        drivers::keyboard::SpecialKey::DownArrow => {
                                            // Navigate down in history
                                            if shell.history_count > 0
                                                && shell.history_position != -1
                                            {
                                                // Clear current input
                                                for _ in 0..shell.input_len {
                                                    console.draw_char('\x08');
                                                }

                                                if shell.history_position
                                                    < (shell.history_count as isize - 1)
                                                {
                                                    shell.history_position += 1;

                                                    // Load command from history
                                                    let hist_idx = shell.history_position as usize;
                                                    shell.input_len = shell.history_lens[hist_idx];
                                                    for i in 0..shell.input_len {
                                                        shell.input_buffer[i] =
                                                            shell.history_buffer[hist_idx][i];
                                                    }

                                                    // Display the command
                                                    let cmd = core::str::from_utf8(
                                                        &shell.input_buffer[..shell.input_len],
                                                    )
                                                    .unwrap_or("");
                                                    console.write_str(cmd);
                                                } else {
                                                    // At the end of history, clear input
                                                    shell.history_position = -1;
                                                    shell.input_len = 0;
                                                }
                                            }
                                        }
                                        _ => {}
                                    }
                                } else if scancode == 0x0E {
                                    if shell.input_len > 0 {
                                        shell.input_len -= 1;
                                        console.draw_char('\x08');
                                    }
                                } else if let Some(ch) =
                                    drivers::keyboard::scancode_to_char_with_modifiers(
                                        scancode,
                                        event.modifiers,
                                    )
                                {
                                    if ch == '\n' {
                                        console.write_str("\n");

                                        let cmd_str = core::str::from_utf8(
                                            &shell.input_buffer[..shell.input_len],
                                        )
                                        .unwrap_or("");

                                        // Add non-empty commands to history
                                        if shell.input_len > 0 {
                                            let hist_idx = shell.history_count % 50;
                                            shell.history_lens[hist_idx] = shell.input_len;
                                            for i in 0..shell.input_len {
                                                shell.history_buffer[hist_idx][i] =
                                                    shell.input_buffer[i];
                                            }
                                            if shell.history_count < 50 {
                                                shell.history_count += 1;
                                            }
                                            shell.history_position = -1;
                                        }

                                        let response = {
                                            let mut cwd_buf =
                                                alloc::string::String::from(terminal_cwd());
                                            let outcome =
                                                shell::run_command(&mut console, &mut cwd_buf, cmd_str);
                                            terminal_set_cwd(&cwd_buf);
                                            match outcome {
                                                shell::ShellOutcome::Handled => "",
                                                shell::ShellOutcome::Clear => {
                                                    console.clear_screen();
                                                    ""
                                                }
                                                shell::ShellOutcome::Exit => {
                                                    "exit: kernel terminal cannot exit"
                                                }
                                                shell::ShellOutcome::Exec(args) => {
                                                    if args.is_empty() {
                                                        "Usage: exec <path>"
                                                    } else {
                                                        terminal_exec(&mut console, &cwd_buf, &args);
                                                        ""
                                                    }
                                                }
                                                shell::ShellOutcome::NotFound => {
                                                    if cmd_str.starts_with("kill ") {
                                                        "kill: not implemented"
                                                    } else if cmd_str.starts_with("killall ") {
                                                        "killall: not implemented"
                                                    } else {
                                                        "Command not found. Type 'help' for available commands."
                                                    }
                                                }
                                            }
                                        };

                                        if response.len() > 0 {
                                            console.write_str(response);
                                            console.write_str("\n");
                                        }

                                        console.write_str("root@dunit:~# ");
                                        shell.input_len = 0;
                                    } else if ch == '\t' {
                                        // Tab autocomplete
                                        let input = core::str::from_utf8(
                                            &shell.input_buffer[..shell.input_len],
                                        )
                                        .unwrap_or("");

                                        let mut matches: [&str; 64] = [""; 64];
                                        let mut match_count = 0;

                                        for &cmd in shell::COMMAND_NAMES {
                                            if cmd.starts_with(input) && match_count < matches.len()
                                            {
                                                matches[match_count] = cmd;
                                                match_count += 1;
                                            }
                                        }

                                        if match_count == 1 {
                                            // Single match - autocomplete
                                            let completion = matches[0];

                                            // Clear current input
                                            for _ in 0..shell.input_len {
                                                console.draw_char('\x08');
                                            }

                                            // Write completed command
                                            shell.input_len = completion.len();
                                            for (i, &b) in completion.as_bytes().iter().enumerate()
                                            {
                                                shell.input_buffer[i] = b;
                                            }
                                            console.write_str(completion);
                                        } else if match_count > 1 {
                                            // Multiple matches - show them
                                            console.write_str("\n");
                                            for i in 0..match_count {
                                                console.write_str(matches[i]);
                                                console.write_str("  ");
                                            }
                                            console.write_str("\nroot@dunit:~# ");

                                            // Redisplay current input
                                            let input_str = core::str::from_utf8(
                                                &shell.input_buffer[..shell.input_len],
                                            )
                                            .unwrap_or("");
                                            console.write_str(input_str);
                                        }
                                    } else {
                                        if shell.input_len < 255 {
                                            let idx = shell.input_len;
                                            shell.input_buffer[idx] = ch as u8;
                                            shell.input_len += 1;
                                            console.draw_char(ch);
                                        }
                                    }
                                }
                            }
                        }
                    }

                    process::scheduler::halt_if(|| {
                        !drivers::keyboard::scancode_pending() && !input::mouse_scroll_pending()
                    });
                }
            } else {
                serial_write("[TERM-ERROR] Failed to get console\r\n");
                screen_log("[FAIL] Failed to get console instance", true);
            }
        } else {
            serial_write("[TERM-ERROR] No framebuffer available\r\n");
            screen_log("[FAIL] No framebuffer available", true);
        }

        loop {
            unsafe {
                core::arch::asm!("hlt");
            }
        }
    } else {
        serial_write("\r\n[BOOT] Starting GUI mode...\r\n");
        serial_write("[GUI-001] Entering GUI initialization\r\n");
    }

    let fb = unsafe { fb_ptr.as_ref() };
    if let Some(fb) = fb {
        serial_write("[GUI-002] Framebuffer available\r\n");
        screen_log("[ OK ] Starting graphics subsystem", false);

        serial_write("[GUI-005] Getting framebuffer parameters\r\n");

        let fb_addr = fb.address as *mut u32;
        let width = fb.width as usize;
        let height = fb.height as usize;
        let pitch = fb.pitch as usize;

        serial_write("[GUI-006] Framebuffer address obtained\r\n");
        serial_write("[GUI-007] Starting UI rendering\r\n");

        serial_write("[RENDER] Initial UI deferred to double-buffered GUI loop\r\n");
        serial_write("[UI] Starting interactive UI loop...\r\n");

        screen_log("[ OK ] Starting built-in GUI shell", false);
        serial_write("[GUI] Starting built-in desktop loop\r\n");
        {
            let _ = (fb_addr, width, height, pitch);
            // Userspace session: launch /app/init as PID 1 — the userspace service
            // manager. init is desktop *policy*: it reads /system/services/*.toml,
            // spawns the listed services (the compositor gui_server among them) and
            // supervises them with its restart policy. The kernel knows nothing
            // about which services exist — it only starts init. gui_server, spawned
            // as init's child, still acquires the display/input master via its own
            // syscalls (ownership is syscall-acquired, not foreground-tied), so the
            // desktop comes up exactly as before. run_foreground_exec drives the
            // scheduler (its enter_user_process loop) so init AND every process it
            // spawns get CPU via PIT preemption.
            serial_write("[GUI] launching /app/init (userspace service manager)\r\n");
            let mut input = command::NoExecInput;
            match command::run_boot_supervisor("/app/init", &mut input) {
                Ok((_path, _exit)) => {
                    serial_write("[GUI] init exited\r\n");
                }
                Err(_) => serial_write("[GUI] init failed to launch\r\n"),
            }
            // init is PID 1 and should never return; idle if it ever does.
            loop {
                unsafe {
                    core::arch::asm!("hlt");
                }
            }
        }
    } else {
        serial_write("[GRAPHICS] No framebuffer available\r\n");
        serial_write("[GRAPHICS] Running in headless mode\r\n");
        serial_write("[INFO] System running without graphics\r\n");

        loop {
            unsafe {
                core::arch::asm!("hlt");
            }
        }
    }
}

fn draw_colored_text(fb: *mut u32, width: usize, x: usize, y: usize, text: &str) {
    let mut current_x = x;
    let mut in_bracket = false;
    let mut bracket_content = false;

    for ch in text.bytes() {
        if ch == b'[' {
            in_bracket = true;
            bracket_content = true;
        } else if ch == b']' {
            in_bracket = false;
        } else if ch == b' ' && bracket_content {
            bracket_content = false;
        }

        let color = if in_bracket || bracket_content || ch == b'[' || ch == b']' {
            0x00ff00
        } else {
            0xffffff
        };

        blit_glyph_5x8(fb, width, current_x, y, ch, color);
        current_x += 6;
    }
}

fn draw_error_text(fb: *mut u32, width: usize, x: usize, y: usize, text: &str) {
    draw_text_direct(fb, width, x, y, text, 0xff0000);
}
