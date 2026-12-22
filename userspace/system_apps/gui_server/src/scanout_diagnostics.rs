//! Bounded phase evidence for the opt-in 1080p scene. It describes compositor
//! work and the logical damage of accepted guest submissions, not host copies.
use core::fmt::{self, Display};

const MAX_REPORTS: u32 = 32;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Counts {
    frames: u64,
    cursor: u64,
    paints: u64,
    presents: u64,
    accepted: u64,
    direct_presents: u64,
    logical_pixels: u64,
    timed_presents: u64,
    present_ns: u64,
    legacy: LegacyCopies,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct LegacyCopies {
    repacked: u64,
    requested: u64,
    accepted: u64,
}

impl LegacyCopies {
    fn add(self, other: Self) -> Option<Self> {
        Some(Self {
            repacked: self.repacked.checked_add(other.repacked)?,
            requested: self.requested.checked_add(other.requested)?,
            accepted: self.accepted.checked_add(other.accepted)?,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Backing {
    Initial,
    Replaced,
    Same,
}

impl Backing {
    const fn label(self) -> &'static str {
        match self {
            Self::Initial => "initial",
            Self::Replaced => "replaced",
            Self::Same => "same",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Transfer {
    rect: [u32; 4],
    full: bool,
    backing: Backing,
}

pub(super) struct Report {
    seq: u32,
    event: &'static str,
    counts: Counts,
    transfer: Option<Transfer>,
}

impl Display for Report {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        let c = self.counts;
        write!(out,
            "seq={} event={} frames={} cursor={} paints={} presents={} accepted={} direct_presents={} logical_pixels={} timed_presents={} present_ns={} repack_bytes={} legacy_requested_bytes={} legacy_accepted_bytes={}",
            self.seq, self.event, c.frames, c.cursor, c.paints, c.presents,
            c.accepted, c.direct_presents, c.logical_pixels, c.timed_presents, c.present_ns,
            c.legacy.repacked, c.legacy.requested, c.legacy.accepted)?;
        if let Some(t) = self.transfer {
            let [x, y, w, h] = t.rect;
            write!(out, " rect={x},{y},{w},{h} full={} backing={}", u8::from(t.full), t.backing.label())?;
        }
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct Trace {
    seq: u32,
    counts: Counts,
    overlay: bool,
    direct: bool,
    // These are accumulated as rendering happens, but committed only after
    // recording any overlay edge. The opening frame is not cursor-only work.
    presents: u64,
    accepted: u64,
    timed_presents: u64,
    present_ns: u64,
    legacy: LegacyCopies,
    transfer: Option<Transfer>,
}

impl Trace {
    pub fn present(&mut self, succeeded: bool, elapsed_ns: Option<u64>) {
        self.presents = self.presents.saturating_add(1);
        self.accepted = self.accepted.saturating_add(u64::from(succeeded));
        if let (true, Some(ns)) = (succeeded, elapsed_ns) {
            self.timed_presents = self.timed_presents.saturating_add(1);
            self.present_ns = self.present_ns.saturating_add(ns);
        }
    }

    pub fn legacy_present(&mut self, payload_bytes: usize, repacked: bool, accepted: bool) {
        let bytes = payload_bytes as u64;
        let delta = LegacyCopies {
            repacked: if repacked { bytes } else { 0 },
            requested: bytes,
            accepted: if accepted { bytes } else { 0 },
        };
        if let Some(total) = self.legacy.add(delta) {
            self.legacy = total;
        } else {
            self.overflow();
        }
    }

    pub fn direct_present(&mut self, damage: Option<[u32; 4]>, width: u32, height: u32, backing: Backing) {
        // There is at most one direct present per compositor loop. A full
        // request has no rectangles; normalize its logical area explicitly.
        if self.transfer.is_some() {
            // Never omit an unexpected second present and certify a partial
            // update using the last rectangle only.
            self.overflow();
            return;
        }
        self.transfer = Some(Transfer {
            rect: damage.unwrap_or([0, 0, width, height]),
            full: damage.is_none(),
            backing,
        });
    }

    // Mark compromised evidence even if it happens before the next report.
    fn overflow(&mut self) {
        if self.seq <= MAX_REPORTS + 1 {
            self.seq = MAX_REPORTS + 1;
        }
    }

    fn emit(&mut self, event: &'static str, transfer: Option<Transfer>, mut report: impl FnMut(Report)) {
        if self.seq == MAX_REPORTS {
            self.overflow();
        }
        if self.seq > MAX_REPORTS + 1 {
            return;
        }
        if self.seq > MAX_REPORTS {
            report(Report { seq: self.seq, event: "overflow", counts: self.counts, transfer: None });
        } else {
            report(Report { seq: self.seq, event, counts: self.counts, transfer });
        }
        self.seq += 1;
    }

    pub fn frame(&mut self, overlay: bool, cursor: bool, direct: bool, painted: bool,
                 mut report: impl FnMut(Report)) {
        if self.seq == 0 {
            self.emit("start", None, &mut report);
        }
        if overlay != self.overlay {
            self.overlay = overlay;
            self.emit(if overlay { "overlay-open" } else { "overlay-close" }, None, &mut report);
        }
        let transfer = self.transfer.take();
        self.counts.frames = self.counts.frames.saturating_add(1);
        self.counts.cursor = self.counts.cursor.saturating_add(u64::from(cursor));
        self.counts.paints = self.counts.paints.saturating_add(u64::from(painted));
        self.counts.presents = self.counts.presents.saturating_add(core::mem::take(&mut self.presents));
        self.counts.accepted = self.counts.accepted.saturating_add(core::mem::take(&mut self.accepted));
        self.counts.timed_presents = self.counts.timed_presents
            .saturating_add(core::mem::take(&mut self.timed_presents));
        self.counts.present_ns = self.counts.present_ns
            .saturating_add(core::mem::take(&mut self.present_ns));
        if let Some(total) = self.counts.legacy.add(core::mem::take(&mut self.legacy)) {
            self.counts.legacy = total;
        } else {
            self.overflow();
        }
        if let Some(t) = transfer {
            self.counts.direct_presents = self.counts.direct_presents.saturating_add(1);
            let area = u64::from(t.rect[2]) * u64::from(t.rect[3]);
            self.counts.logical_pixels = self.counts.logical_pixels.saturating_add(area);
        }
        if direct != self.direct {
            self.direct = direct;
            self.emit(if direct { "promote" } else { "demote" }, transfer, &mut report);
        } else if transfer.is_some() {
            self.emit("direct-present", transfer, &mut report);
        } else if self.seq == MAX_REPORTS + 1 {
            self.emit("overflow", None, &mut report);
        }
    }
}
