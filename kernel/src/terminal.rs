use crate::drivers::display;
use crate::sync::SpinLock;
// Every scanout-writing primitive honors the existing display-master lease.
// Terminal history and serial output continue while userspace owns the display.

pub(crate) struct FbConsole {
    width: usize,
    height: usize,
    scrollback: ScrollbackState,
    cursor_x: usize,
    cursor_y: usize,
    char_width: usize,
    char_height: usize,
    fg_color: u32,
    bg_color: u32,
    /// Active 16-color ANSI palette (0..=7 normal, 8..=15 bright), fed by the
    /// configured theme (`term_theme`). Stored as 0x00RRGGBB (framebuffer is
    /// XRGB), so SGR 30-37/90-97 index straight into it.
    palette: [u32; 16],
    /// Default foreground the terminal falls back to (SGR 0 / 39 restore this).
    default_fg: u32,
    /// SGR bold flag: makes a subsequent 30-37 select the bright slot.
    bold: bool,
    /// Escape-sequence parser state (lets ESC[…m / ESC[2J render instead of
    /// painting the raw escape bytes as glyphs). See `draw_char`.
    esc: EscState,
    /// CSI numeric-parameter accumulator and the parsed parameter list.
    csi_cur: u32,
    csi_params: [u32; 8],
    csi_n: usize,
    csi_has_param: bool,
}

/// Escape-sequence parser state. `Normal` draws glyphs; `Esc` saw `0x1B`; `Csi`
/// is inside a `ESC [` control sequence accumulating parameters until a final.
#[derive(Clone, Copy, PartialEq, Eq)]
enum EscState {
    Normal,
    Esc,
    Csi,
}

/// Framebuffer is XRGB — drop the theme's 0xFF alpha byte so a `0xAARRGGBB`
/// preset color writes cleanly as a pixel.
#[inline]
const fn rgb(color: u32) -> u32 {
    color & 0x00FF_FFFF
}

/// Build the 16-slot XRGB palette from a theme (0..=7 normal, 8..=15 bright).
const fn palette_from(t: &term_theme::TermTheme) -> [u32; 16] {
    let mut p = [0u32; 16];
    let mut i = 0;
    while i < 8 {
        p[i] = rgb(t.ansi[i]);
        p[i + 8] = rgb(t.ansi_bright[i]);
        i += 1;
    }
    p
}

const MAX_COLS: usize = 160;
const SCROLLBACK_LINES: usize = 512;
const DEFAULT_FG_COLOR: u32 = 0xFFFFFF;

struct ScrollbackState {
    lines: [[u8; MAX_COLS]; SCROLLBACK_LINES],
    colors: [[u32; MAX_COLS]; SCROLLBACK_LINES],
    lens: [usize; SCROLLBACK_LINES],
    len: usize,
    active_line: usize,
    viewport_top: usize,
    view_at_bottom: bool,
}
impl ScrollbackState {
    const fn new() -> Self {
        Self {
            lines: [[b' '; MAX_COLS]; SCROLLBACK_LINES],
            colors: [[DEFAULT_FG_COLOR; MAX_COLS]; SCROLLBACK_LINES],
            lens: [0; SCROLLBACK_LINES],
            len: 1,
            active_line: 0,
            viewport_top: 0,
            view_at_bottom: true,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CursorInfo {
    pub x: u32,
    pub y: u32,
    pub char_width: u32,
    pub char_height: u32,
}

impl FbConsole {
    pub(crate) const fn new(width: usize, height: usize) -> Self {
        Self {
            width,
            height,
            scrollback: ScrollbackState::new(),
            cursor_x: 0,
            cursor_y: 0,
            char_width: 8,
            char_height: 16,
            fg_color: rgb(term_theme::DEFAULT.fg),
            bg_color: rgb(term_theme::DEFAULT.bg),
            palette: palette_from(term_theme::DEFAULT),
            default_fg: rgb(term_theme::DEFAULT.fg),
            bold: false,
            esc: EscState::Normal,
            csi_cur: 0,
            csi_params: [0; 8],
            csi_n: 0,
            csi_has_param: false,
        }
    }

    fn max_chars(&self) -> usize {
        (self.width / self.char_width).min(MAX_COLS)
    }

    fn visible_rows(&self) -> usize {
        self.height / self.char_height
    }

    fn reset_scrollback(&mut self) {
        let sb = &mut self.scrollback;
        for row in 0..SCROLLBACK_LINES {
            sb.lens[row] = 0;
            sb.lines[row].fill(b' ');
            sb.colors[row].fill(DEFAULT_FG_COLOR);
        }
        sb.len = 1;
        sb.active_line = 0;
        sb.viewport_top = 0;
        sb.view_at_bottom = true;
    }

    fn clear_pixels(&mut self) {
        self.clear_pixel_rows(self.height);
    }

    fn clear_pixel_rows(&mut self, rows: usize) {
        // One bounded row per display lease, so acquisition/modeset need not
        // wait for an entire viewport clear. Use current geometry while writing.
        for row in 0..rows.min(self.height) {
            display::with_console_framebuffer(|framebuffer| {
                if row >= framebuffer.height as usize {
                    return;
                }
                let width = self.width.min(framebuffer.width as usize);
                let offset = row * framebuffer.pitch as usize / 4;
                for column in 0..width {
                    unsafe {
                        (framebuffer.address as *mut u32)
                            .add(offset + column)
                            .write_volatile(self.bg_color);
                    }
                }
            });
        }
        let flush_rows = rows.min(self.height);
        if flush_rows > 0 && self.width > 0 {
            display::present_console(Some((0, 0, self.width as u32, flush_rows as u32)));
        }
    }

    fn follow_bottom(&mut self) {
        let rows = self.visible_rows();
        let sb = &mut self.scrollback;
        sb.viewport_top = sb.len.saturating_sub(rows);
        sb.view_at_bottom = true;
        self.cursor_y = sb.active_line.saturating_sub(sb.viewport_top);
    }

    fn append_history_line(&mut self) {
        let sb = &mut self.scrollback;
        if sb.len < SCROLLBACK_LINES {
            sb.active_line = sb.len;
            sb.len += 1;
        } else {
            for row in 1..SCROLLBACK_LINES {
                sb.lines[row - 1] = sb.lines[row];
                sb.colors[row - 1] = sb.colors[row];
                sb.lens[row - 1] = sb.lens[row];
            }
            sb.active_line = SCROLLBACK_LINES - 1;
        }
        let al = sb.active_line;
        sb.lens[al] = 0;
        sb.lines[al].fill(b' ');
        sb.colors[al].fill(self.fg_color);
    }

    fn write_history_char(&mut self, ch: u8) {
        if self.cursor_x >= self.max_chars() {
            self.cursor_x = 0;
            self.append_history_line();
            self.follow_bottom();
            self.render_viewport();
        }
        let sb = &mut self.scrollback;
        let line = sb.active_line;
        let col = self.cursor_x;
        if line < SCROLLBACK_LINES && col < MAX_COLS {
            sb.lines[line][col] = ch;
            sb.colors[line][col] = self.fg_color;
            if sb.lens[line] <= col {
                sb.lens[line] = col + 1;
            }
        }
    }

    fn erase_history_char(&mut self) {
        if self.cursor_x == 0 {
            return;
        }
        self.cursor_x -= 1;
        let sb = &mut self.scrollback;
        let line = sb.active_line;
        let col = self.cursor_x;
        if line < SCROLLBACK_LINES && col < MAX_COLS {
            sb.lines[line][col] = b' ';
            sb.colors[line][col] = self.fg_color;
            while sb.lens[line] > 0 && sb.lines[line][sb.lens[line] - 1] == b' ' {
                sb.lens[line] -= 1;
            }
        }
    }

    fn render_viewport(&mut self) {
        self.clear_pixels();
        let rows = self.visible_rows();
        let max_chars = self.max_chars();
        for screen_row in 0..rows {
            let history_row = self.scrollback.viewport_top + screen_row;
            if history_row >= self.scrollback.len {
                break;
            }
            let len = self.scrollback.lens[history_row].min(max_chars);
            for col in 0..len {
                let ch = self.scrollback.lines[history_row][col];
                let color = self.scrollback.colors[history_row][col];
                self.draw_glyph_color(col, screen_row, ch, color);
            }
        }
        let sb = &self.scrollback;
        if sb.active_line >= sb.viewport_top && sb.active_line < sb.viewport_top + rows {
            self.cursor_y = sb.active_line - sb.viewport_top;
        } else {
            self.cursor_y = rows.saturating_sub(1);
        }
    }

    pub fn scroll_view(&mut self, lines: i32) {
        let rows = self.visible_rows();
        let sb = &mut self.scrollback;
        let max_top = sb.len.saturating_sub(rows);
        if lines < 0 {
            sb.viewport_top = sb
                .viewport_top
                .saturating_sub(lines.unsigned_abs() as usize);
        } else {
            sb.viewport_top = sb.viewport_top.saturating_add(lines as usize).min(max_top);
        }
        sb.view_at_bottom = sb.viewport_top == max_top;
        let at_bottom = sb.view_at_bottom;
        self.render_viewport();
        self.draw_cursor(at_bottom);
    }

    pub fn clear_screen(&mut self) {
        self.clear_pixels();
        self.reset_scrollback();
        self.cursor_x = 0;
        self.cursor_y = 0;
    }

    pub fn clear_top_area(&mut self, lines: usize) {
        self.clear_pixel_rows(lines.saturating_mul(self.char_height));
    }

    pub fn cursor_info(&self) -> CursorInfo {
        CursorInfo {
            x: (self.cursor_x * self.char_width) as u32,
            y: (self.cursor_y * self.char_height) as u32,
            char_width: self.char_width as u32,
            char_height: self.char_height as u32,
        }
    }

    pub fn set_fg_color(&mut self, color: u32) {
        self.fg_color = color;
    }

    pub fn reset_fg_color(&mut self) {
        self.fg_color = DEFAULT_FG_COLOR;
    }

    /// Install a color theme: the 16 ANSI slots + default fg/bg are taken from
    /// `theme` (the shared `term_theme` presets — single source of truth), then
    /// the viewport is repainted so the new background takes effect immediately.
    pub fn set_theme(&mut self, theme: &term_theme::TermTheme) {
        self.palette = palette_from(theme);
        self.default_fg = rgb(theme.fg);
        self.fg_color = rgb(theme.fg);
        self.bg_color = rgb(theme.bg);
        self.bold = false;
        self.render_viewport();
        self.draw_cursor(true);
    }

    /// Feed one byte while inside an ESC/CSI sequence (see `draw_char`).
    fn handle_escape(&mut self, c: char) {
        match self.esc {
            EscState::Esc => {
                if c == '[' {
                    self.esc = EscState::Csi;
                    self.csi_cur = 0;
                    self.csi_n = 0;
                    self.csi_has_param = false;
                } else {
                    // Non-CSI escape (ESC c, ESC( …) — unsupported; resume normal.
                    self.esc = EscState::Normal;
                }
            }
            EscState::Csi => {
                if c.is_ascii_digit() {
                    self.csi_cur = self.csi_cur.saturating_mul(10) + (c as u32 - '0' as u32);
                    self.csi_has_param = true;
                } else if c == ';' {
                    self.push_csi_param();
                } else if ('\u{40}'..='\u{7e}').contains(&c) {
                    // Final byte: commit the pending parameter, then dispatch.
                    self.push_csi_param();
                    self.dispatch_csi(c);
                    self.esc = EscState::Normal;
                }
                // else: intermediate/private byte (e.g. '?') — ignore, keep scanning.
            }
            EscState::Normal => {}
        }
    }

    fn push_csi_param(&mut self) {
        if self.csi_n < self.csi_params.len() {
            self.csi_params[self.csi_n] = self.csi_cur;
            self.csi_n += 1;
        }
        self.csi_cur = 0;
    }

    fn dispatch_csi(&mut self, final_byte: char) {
        match final_byte {
            'm' => self.apply_sgr(),
            // ESC[2J clears the whole screen (the `clear`/TUI reset); plain
            // ESC[J (erase-below) is left alone in this append-only model.
            'J' => {
                if self.csi_n >= 1 && self.csi_params[0] == 2 {
                    self.clear_screen();
                }
            }
            // Cursor addressing: a scrollback console can't jump to arbitrary
            // rows, so honor the column reset of the common ESC[H (paired w/ 2J).
            'H' | 'f' => self.cursor_x = 0,
            // 'K' erase-in-line and the rest: no-op for sequential output.
            _ => {}
        }
    }

    /// Apply one SGR (`ESC[…m`) run to the live foreground color.
    fn apply_sgr(&mut self) {
        let n = if self.csi_n == 0 { 1 } else { self.csi_n }; // bare ESC[m == ESC[0m
        let mut i = 0;
        while i < n {
            let p = if self.csi_n == 0 {
                0
            } else {
                self.csi_params[i]
            };
            match p {
                0 => {
                    self.fg_color = self.default_fg;
                    self.bold = false;
                }
                1 => self.bold = true,
                22 => self.bold = false,
                30..=37 => {
                    let idx = (p - 30) as usize + if self.bold { 8 } else { 0 };
                    self.fg_color = self.palette[idx];
                }
                39 => self.fg_color = self.default_fg,
                90..=97 => self.fg_color = self.palette[(p - 90) as usize + 8],
                38 => {
                    // Extended fg: 38;2;r;g;b (truecolor) or 38;5;n (256-color).
                    if i + 1 < n {
                        let mode = self.csi_params[i + 1];
                        if mode == 2 && i + 4 < n {
                            let r = self.csi_params[i + 2] & 0xFF;
                            let g = self.csi_params[i + 3] & 0xFF;
                            let b = self.csi_params[i + 4] & 0xFF;
                            self.fg_color = (r << 16) | (g << 8) | b;
                            i += 4;
                        } else if mode == 5 && i + 2 < n {
                            self.fg_color = self.xterm256(self.csi_params[i + 2]);
                            i += 2;
                        }
                    }
                }
                _ => {} // 40-49 (background), 2-9, etc. — not modeled here.
            }
            i += 1;
        }
    }

    /// Map an xterm-256 index to an XRGB color (0-15 use the theme palette).
    fn xterm256(&self, n: u32) -> u32 {
        if n < 16 {
            return self.palette[n as usize];
        }
        if n >= 232 {
            let l = 8 + (n - 232) * 10;
            return (l << 16) | (l << 8) | l;
        }
        let n = n - 16;
        let (r, g, b) = ((n / 36) % 6, (n / 6) % 6, n % 6);
        let conv = |v: u32| if v == 0 { 0 } else { 55 + v * 40 };
        (conv(r) << 16) | (conv(g) << 8) | conv(b)
    }

    pub fn draw_char(&mut self, c: char) {
        // Escape-sequence handling comes first: while inside an ESC/CSI sequence
        // we CONSUME bytes (never draw them), so SGR color runs (ESC[…m) and
        // ESC[2J/H control the terminal instead of printing as garbage glyphs.
        if self.esc != EscState::Normal {
            self.handle_escape(c);
            return;
        }
        if c == '\x1b' {
            self.esc = EscState::Esc;
            return;
        }

        if c == '\n' {
            self.cursor_x = 0;
            self.append_history_line();
            self.follow_bottom();
            self.render_viewport();
            return;
        }

        if c == '\r' {
            self.cursor_x = 0;
            return;
        }

        if !self.scrollback.view_at_bottom {
            self.follow_bottom();
            self.render_viewport();
        }

        if c == '\x08' {
            if self.cursor_x > 0 {
                self.erase_history_char();
                self.draw_glyph(self.cursor_x, self.cursor_y, b' ');
            }
            return;
        }

        let max_chars = self.max_chars();
        if self.cursor_x >= max_chars {
            self.cursor_x = 0;
            self.append_history_line();
            self.follow_bottom();
            self.render_viewport();
        }

        let ch_byte = match c {
            '░' => 0xB0,
            '▒' => 0xB1,
            '▓' => 0xB2,
            '█' => 0xDB,
            c if (c as u32) < 256 => c as u8,
            _ => b'?',
        };

        self.write_history_char(ch_byte);
        if self.scrollback.view_at_bottom {
            self.draw_glyph(self.cursor_x, self.cursor_y, ch_byte);
        }
        self.cursor_x += 1;
    }

    fn draw_glyph(&mut self, char_x: usize, char_y: usize, ch: u8) {
        self.draw_glyph_color(char_x, char_y, ch, self.fg_color);
    }

    fn draw_glyph_color(&mut self, char_x: usize, char_y: usize, ch: u8, fg_color: u32) {
        let glyph = get_font_glyph(ch);
        let px_x = char_x * self.char_width;
        let px_y = char_y * self.char_height;
        display::with_console_framebuffer(|framebuffer| {
            for row in 0..self.char_height {
                if px_y + row >= framebuffer.height as usize {
                    break;
                }
                let glyph_row = glyph[row];
                let offset = (px_y + row) * (framebuffer.pitch as usize / 4) + px_x;
                for col in 0..self.char_width {
                    if px_x + col >= framebuffer.width as usize {
                        break;
                    }
                    let bit = (glyph_row >> (7 - col)) & 1;
                    let color = if bit == 1 { fg_color } else { self.bg_color };
                    unsafe {
                        (framebuffer.address as *mut u32)
                            .add(offset + col)
                            .write_volatile(color);
                    }
                }
            }
        });
        display::present_console(Some((
            px_x as u32,
            px_y as u32,
            self.char_width as u32,
            self.char_height as u32,
        )));
    }

    pub fn draw_cursor(&mut self, visible: bool) {
        let px_x = self.cursor_x * self.char_width;
        let px_y = self.cursor_y * self.char_height;
        let color = if visible {
            self.fg_color
        } else {
            self.bg_color
        };
        display::with_console_framebuffer(|framebuffer| {
            for row in (self.char_height - 2)..self.char_height {
                if px_y + row >= framebuffer.height as usize {
                    break;
                }
                for col in 0..self.char_width {
                    if px_x + col >= framebuffer.width as usize {
                        break;
                    }
                    let offset = (px_y + row) * (framebuffer.pitch as usize / 4) + px_x + col;
                    unsafe {
                        (framebuffer.address as *mut u32)
                            .add(offset)
                            .write_volatile(color);
                    }
                }
            }
        });
        display::present_console(Some((
            px_x as u32,
            (px_y + self.char_height - 2) as u32,
            self.char_width as u32,
            2,
        )));
    }
}

fn get_font_glyph(ch: u8) -> &'static [u8; 16] {
    // Classic 8x16 VGA/console bitmap (kernel/src/console_font.rs). Byte N maps
    // straight to glyph N (CP437 layout), so the framebuffer terminal renders
    // full-height cells and reads like a real Linux TTY.
    &crate::console_font::FONT_8X16[ch as usize]
}

struct ConsoleState {
    initialized: bool,
    console: FbConsole,
}

// Initialize the large history in static storage, never on a boot stack.
// Timer IRQs never access console state and preempt only CPL3. Rendering on
// the kernel shell keeps interrupts enabled; console -> display is the lock order.
static CONSOLE: SpinLock<ConsoleState> = SpinLock::new(ConsoleState {
    initialized: false,
    console: FbConsole::new(0, 0),
});

fn serial_write_text(text: &str) {
    crate::serial::write_record(|writer| {
        for part in text.split_inclusive('\n') {
            if let Some(line) = part.strip_suffix('\n') {
                let _ = writer.write_str(line);
                let _ = writer.write_str("\r\n");
            } else {
                let _ = writer.write_str(part);
            }
        }
    });
}

pub fn init() -> bool {
    let Some(framebuffer) = display::framebuffer_snapshot() else {
        return false;
    };
    let mut state = CONSOLE.lock();
    assert!(!state.initialized, "terminal initialized twice");
    state.console.width = framebuffer.width as usize;
    state.console.height = framebuffer.height as usize;
    state.initialized = true;
    true
}

fn with_console<R>(f: impl FnOnce(&mut FbConsole) -> R) -> Option<R> {
    let mut state = CONSOLE.lock();
    if !state.initialized {
        return None;
    }
    if let Some(framebuffer) = display::framebuffer_snapshot() {
        let width = framebuffer.width as usize;
        let height = framebuffer.height as usize;
        if state.console.width != width || state.console.height != height {
            state.console.width = width;
            state.console.height = height;
            state.console.follow_bottom();
        }
    }
    Some(f(&mut state.console))
}

/// A shell output handle. Each operation releases ownership before returning;
/// retaining this handle across commands or HAL entry retains no console lock.
pub struct Console(());

pub fn console() -> Option<Console> {
    CONSOLE.lock().initialized.then_some(Console(()))
}

impl Console {
    pub fn write_str(&mut self, text: &str) {
        // Serial I/O is independent and must not extend the console guard.
        serial_write_text(text);
        self.write_display_str(text);
    }

    pub fn write_display_str(&mut self, text: &str) {
        // Bound each ownership scope even for a large syscall/shell output.
        let mut chars = text.chars();
        loop {
            let mut chunk = ['\0'; 64];
            let mut count = 0;
            for slot in &mut chunk {
                let Some(ch) = chars.next() else {
                    break;
                };
                *slot = ch;
                count += 1;
            }
            if count == 0 {
                break;
            }
            with_console(|console| {
                for &ch in &chunk[..count] {
                    console.draw_char(ch);
                }
            });
        }
    }

    pub fn draw_char(&mut self, ch: char) {
        with_console(|console| console.draw_char(ch));
    }

    pub fn draw_cursor(&mut self, show: bool) {
        with_console(|console| console.draw_cursor(show));
    }

    pub fn scroll_view(&mut self, lines: i32) {
        with_console(|console| console.scroll_view(lines));
    }

    pub fn clear_screen(&mut self) {
        with_console(FbConsole::clear_screen);
    }

    pub fn clear_top_area(&mut self, lines: usize) {
        with_console(|console| console.clear_top_area(lines));
    }

    pub fn set_theme(&mut self, theme: &term_theme::TermTheme) {
        with_console(|console| console.set_theme(theme));
    }

    pub fn set_fg_color(&mut self, color: u32) {
        with_console(|console| console.set_fg_color(color));
    }

    pub fn reset_fg_color(&mut self) {
        with_console(FbConsole::reset_fg_color);
    }
}

pub fn get_cursor_info() -> Option<CursorInfo> {
    with_console(|console| console.cursor_info())
}
