//! Interactive line state. The PTY sees one bounded preview until submission.
use super::{cwd, out, run, PROMPT_DEFAULT};
use alloc::{format, string::String, vec::Vec};

const MAX_LINE: usize = 4096;
const HISTORY_LIMIT: usize = 128;

#[derive(Default)]
enum Escape {
    #[default]
    Text,
    Start,
    Csi {
        number: u16,
        plain: bool,
    },
    Ss3,
}

#[derive(Default)]
struct Paste {
    text: String,
    too_long: bool,
    after_cr: bool,
}

pub(super) struct Editor {
    line: String,
    cursor: usize,
    template: String,
    prompt: String,
    columns: usize,
    history: Vec<String>,
    history_pos: usize,
    draft: (String, usize),
    escape: Escape,
    decoder: dunit_shell::Utf8Decoder,
    paste: Option<Paste>,
}

impl Editor {
    pub(super) fn new(template: &str, columns: usize) -> Self {
        let template = template.trim_end();
        let template =
            if template.is_empty() || template == "dsh" || template.chars().any(char::is_control) {
                PROMPT_DEFAULT
            } else {
                template
            };
        Self {
            line: String::new(),
            cursor: 0,
            template: String::from(template),
            prompt: String::new(),
            columns: columns.clamp(8, 256),
            history: Vec::new(),
            history_pos: 0,
            draft: Default::default(),
            escape: Default::default(),
            decoder: Default::default(),
            paste: None,
        }
    }

    pub(super) fn start(&mut self) {
        let directory = cwd().unwrap_or_else(|_| String::from("?"));
        let directory: String = directory
            .chars()
            .map(|ch| if ch.is_control() { '�' } else { ch })
            .collect();
        self.prompt = self.template.replace("{cwd}", &directory);
        let limit = (self.columns / 2).max(4) - 1;
        if self.prompt.chars().count() > limit {
            let basename = directory.rsplit('/').find(|s| !s.is_empty()).unwrap_or("/");
            if self.template.contains("{cwd}") {
                let mut tail = basename
                    .chars()
                    .rev()
                    .take(limit.saturating_sub(4))
                    .collect::<Vec<_>>();
                tail.reverse();
                self.prompt = if tail.is_empty() {
                    String::from("$")
                } else {
                    format!("…/{} $", tail.into_iter().collect::<String>())
                };
            } else {
                self.prompt = self.prompt.chars().take(limit - 1).collect();
                self.prompt.push('…');
            }
        }
        self.prompt.push(' ');
        out("\x1b[?2004h\x1b7");
        self.redraw();
    }

    // Returns true for EOF on an empty command line.
    pub(super) fn feed(&mut self, byte: u8) -> bool {
        if byte == 0x03 {
            self.escape = Escape::Text;
            self.decoder = Default::default();
            self.paste = None;
            self.finish_line("^C");
            self.reset_line();
            self.start();
            return false;
        }
        if byte == 0x1b {
            self.escape = Escape::Start;
            self.decoder = Default::default();
            return false;
        }
        match core::mem::take(&mut self.escape) {
            Escape::Start if byte == b'[' => {
                self.escape = Escape::Csi {
                    number: 0,
                    plain: true,
                };
            }
            Escape::Start if byte == b'O' => self.escape = Escape::Ss3,
            Escape::Start | Escape::Text => return self.text(byte),
            Escape::Csi { number, plain } if !(0x40..=0x7e).contains(&byte) => {
                self.escape = Escape::Csi {
                    number: number
                        .saturating_mul(10)
                        .saturating_add(u16::from(byte.saturating_sub(b'0'))),
                    plain: plain && byte.is_ascii_digit(),
                };
            }
            Escape::Csi { number, plain } => self.control(byte, plain.then_some(number)),
            Escape::Ss3 => self.control(byte, Some(0)),
        }
        false
    }

    fn text(&mut self, byte: u8) -> bool {
        let Some(ch) = self.decoder.push(byte) else {
            return false;
        };
        if let Some(paste) = &mut self.paste {
            let after_cr = core::mem::replace(&mut paste.after_cr, ch == '\r');
            let ch = match ch {
                '\n' if after_cr => return false,
                '\r' | '\n' | '\t' => ' ',
                ch if ch.is_control() => return false,
                ch => ch,
            };
            if paste.text.len() + ch.len_utf8() + self.line.len() <= MAX_LINE {
                paste.text.push(ch);
            } else {
                paste.too_long = true;
            }
            return false;
        }
        match ch {
            '\r' | '\n' => self.submit(),
            '\u{04}' if self.line.is_empty() => {
                self.finish_line("");
                return true;
            }
            '\u{04}' => self.delete_forward(),
            '\u{08}' | '\u{7f}' => {
                let start = dunit_shell::previous_boundary(&self.line, self.cursor);
                self.line.drain(start..self.cursor);
                self.cursor = start;
            }
            '\u{0c}' => {
                out("\x1b[2J\x1b[H\x1b7");
            }
            '\u{01}' => self.cursor = 0,
            '\u{05}' => self.cursor = self.line.len(),
            '\u{0b}' => self.line.truncate(self.cursor),
            '\u{15}' => {
                self.line.drain(..self.cursor);
                self.cursor = 0;
            }
            '\u{17}' => {
                let before = self.line[..self.cursor].trim_end_matches(char::is_whitespace);
                let start = before
                    .rfind(char::is_whitespace)
                    .map_or(0, |at| dunit_shell::next_boundary(before, at));
                self.line.drain(start..self.cursor);
                self.cursor = start;
            }
            ch if !ch.is_control() && self.line.len() + ch.len_utf8() <= MAX_LINE => {
                self.line.insert(self.cursor, ch);
                self.cursor += ch.len_utf8();
            }
            ch if !ch.is_control() => out("\x07"),
            _ => return false,
        }
        // Submission has already opened the new prompt.
        if !matches!(ch, '\r' | '\n') {
            self.redraw();
        }
        false
    }

    fn control(&mut self, final_byte: u8, number: Option<u16>) {
        if let Some(paste) = self.paste.take() {
            if final_byte == b'~' && number == Some(201) {
                if paste.too_long {
                    self.finish_line("");
                    out("dsh: paste exceeds the 4096-byte input limit\n");
                    self.start();
                } else {
                    self.line.insert_str(self.cursor, &paste.text);
                    self.cursor += paste.text.len();
                    self.redraw();
                }
            } else {
                self.paste = Some(paste);
            }
            return;
        }
        match (final_byte, number) {
            (b'~', Some(200)) => {
                self.paste = Some(Paste::default());
                return;
            }
            (b'A', Some(0 | 1)) => self.recall(true),
            (b'B', Some(0 | 1)) => self.recall(false),
            (b'C', Some(0 | 1)) => {
                self.cursor = dunit_shell::next_boundary(&self.line, self.cursor)
            }
            (b'D', Some(0 | 1)) => {
                self.cursor = dunit_shell::previous_boundary(&self.line, self.cursor)
            }
            (b'H', Some(0 | 1)) | (b'~', Some(1 | 7)) => self.cursor = 0,
            (b'F', Some(0 | 1)) | (b'~', Some(4 | 8)) => self.cursor = self.line.len(),
            (b'~', Some(3)) => self.delete_forward(),
            _ => return,
        }
        self.redraw();
    }

    fn delete_forward(&mut self) {
        if self.cursor < self.line.len() {
            self.line.remove(self.cursor);
        }
    }

    fn recall(&mut self, older: bool) {
        if older && self.history_pos > 0 {
            if self.history_pos == self.history.len() {
                self.draft = (self.line.clone(), self.cursor);
            }
            self.history_pos -= 1;
        } else if !older && self.history_pos < self.history.len() {
            self.history_pos += 1;
        } else {
            return;
        }
        if let Some(entry) = self.history.get(self.history_pos) {
            self.line.clone_from(entry);
            self.cursor = self.line.len();
        } else {
            self.line.clone_from(&self.draft.0);
            self.cursor = self.draft.1;
        }
    }

    fn reset_line(&mut self) -> String {
        self.cursor = 0;
        self.history_pos = self.history.len();
        self.draft = Default::default();
        core::mem::take(&mut self.line)
    }

    fn submit(&mut self) {
        self.finish_line("");
        let entered = self.reset_line();
        if !entered.trim().is_empty() && self.history.last() != Some(&entered) {
            if self.history.len() == HISTORY_LIMIT {
                self.history.remove(0);
            }
            self.history.push(entered.clone());
            self.history_pos = self.history.len();
        }
        run(&entered);
        super::ensure_line_start();
        self.start();
    }

    fn finish_line(&self, ending: &str) {
        out(&format!(
            "\x1b[?2004l\x1b8\x1b[J\x1b[36m{}\x1b[39m{}{ending}\n",
            self.prompt, self.line
        ));
    }

    fn redraw(&self) {
        let (preview, caret) = preview(
            &self.line,
            self.cursor,
            self.columns - self.prompt.chars().count() - 1,
        );
        let mut update = format!("\x1b8\x1b[J\x1b[36m{}\x1b[39m{preview}", self.prompt);
        if caret < preview.len() {
            // Reprinting the same prefix places the caret across soft wraps
            // without guessing how many physical rows the window has now.
            update.push_str("\x1b8\x1b[36m");
            update.push_str(&self.prompt);
            update.push_str("\x1b[39m");
            update.push_str(&preview[..caret]);
        }
        out(&update);
    }
}

fn preview(text: &str, caret: usize, columns: usize) -> (String, usize) {
    if text.chars().count() <= columns {
        return (String::from(text), caret);
    }
    // Keep context on both sides of the caret, reserving both edge markers.
    let space = columns.saturating_sub(2).max(1);
    let after = text[caret..].chars().take(space / 3).count();
    let mut start = caret;
    for (at, _) in text[..caret].char_indices().rev().take(space - after) {
        start = at;
    }
    let mut preview = String::new();
    if start > 0 {
        preview.push('‹');
    }
    let mut visible_caret = preview.len();
    let mut end = start;
    for (offset, ch) in text[start..].char_indices().take(space) {
        end = start + offset + ch.len_utf8();
        preview.push(ch);
        if end <= caret {
            visible_caret = preview.len();
        }
    }
    if end < text.len() {
        preview.push('›');
    }
    (preview, visible_caret)
}
