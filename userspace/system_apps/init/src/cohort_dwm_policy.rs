//! Bounded state and fixed catalog for the optional DWM-owned Wing UI. Report
//! PID is consistency metadata from a private owner-bound channel, never an
//! arbitrary registered child or process capability.
use libdunit::private_wing_dwm_fixture as wire;

pub fn exact_catalog(text: &str) -> bool {
    if text.len() > 512 { return false; }
    let mut seen = 0u8;
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') { continue; }
        let Some((key, value)) = line.split_once('=') else { return false; };
        let value = value.trim();
        let bit = match key.trim() {
            "format" if value == "1" => 1,
            "dwm" if quoted(value, wire::DWM) => 2,
            "ui" if quoted(value, wire::UI) => 4,
            "web" if quoted(value, wire::WEB) => 8,
            "network" if quoted(value, wire::NETWORK) => 16,
            _ => return false,
        };
        if seen & bit != 0 { return false; }
        seen |= bit;
    }
    seen == 31
}

fn quoted(value: &str, exact: &str) -> bool {
    value.strip_prefix('"').and_then(|v| v.strip_suffix('"')) == Some(exact)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage { AwaitReady, AwaitSpawn, AwaitBootstrap, Bootstrapped, NoUi, Reaped }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Ready,
    Spawned(u32),
    Bootstrapped(u32),
    Reaped { pid: u32, kind: i32, code: i32 },
    FailedNoUi(i32),
    FailedOwned { pid: u32, code: i32 },
    Invalid,
}

pub struct Tracker {
    dwm_pid: u32,
    stage: Stage,
    ui_pid: Option<u32>,
    broken: bool,
    selection_closed: bool,
}

impl Tracker {
    pub fn new(dwm_pid: u32) -> Self {
        Self { dwm_pid, stage: Stage::AwaitReady, ui_pid: None, broken: dwm_pid <= 1 || dwm_pid == u32::MAX, selection_closed: false }
    }

    /// Once the real supervisor retires or reaches an expired deadline,
    /// late reports may still establish cleanup identity, never selection.
    pub fn close_selection(&mut self) { self.selection_closed = true; }
    pub fn bootstrap_reported(&self) -> bool { self.stage == Stage::Bootstrapped }
    pub fn ready_for_select(&self) -> bool {
        self.bootstrap_reported() && !self.broken && !self.selection_closed
    }
    pub fn ui_pid(&self) -> Option<u32> { self.ui_pid }
    pub fn ui_reaped(&self) -> bool { self.stage == Stage::Reaped }
    pub fn no_ui(&self) -> bool { self.stage == Stage::NoUi }
    pub fn finished(&self) -> bool { self.ui_reaped() || self.no_ui() }

    fn invalid(&mut self) -> Event { self.broken = true; Event::Invalid }

    pub fn accept(&mut self, packet: &[u8]) -> Event {
        let Some(f) = wire::Frame::decode(packet) else { return self.invalid(); };
        // If a *known* actual child was already reported, retain its owner
        // identity on a protocol failure. Only a later authenticated exact
        // REAPED report may confirm cleanup; never register a different PID.
        if f.op == wire::REAPED && self.ui_pid == Some(f.pid)
            && matches!(self.stage, Stage::AwaitBootstrap | Stage::Bootstrapped) {
            self.stage = Stage::Reaped;
            return Event::Reaped { pid: f.pid, kind: f.kind, code: f.code };
        }
        if self.broken { return Event::Invalid; }
        match (self.stage, f.op) {
            (Stage::AwaitReady, wire::READY) if f.pid == self.dwm_pid => {
                self.stage = Stage::AwaitSpawn; Event::Ready
            }
            (Stage::AwaitSpawn, wire::SPAWNED) if f.pid != self.dwm_pid && f.pid > 1 => {
                self.stage = Stage::AwaitBootstrap; self.ui_pid = Some(f.pid); Event::Spawned(f.pid)
            }
            (Stage::AwaitBootstrap, wire::BOOTSTRAPPED) if self.ui_pid == Some(f.pid) => {
                self.stage = Stage::Bootstrapped; Event::Bootstrapped(f.pid)
            }
            (Stage::AwaitReady | Stage::AwaitSpawn, wire::FAILURE) if f.pid == 0 => {
                self.stage = Stage::NoUi; self.broken = true; Event::FailedNoUi(f.code)
            }
            (Stage::AwaitBootstrap | Stage::Bootstrapped, wire::FAILURE) if self.ui_pid == Some(f.pid) => {
                self.broken = true; Event::FailedOwned { pid: f.pid, code: f.code }
            }
            _ => self.invalid(),
        }
    }
}
