//! Bounded SDK-local recording of acknowledged gui-v1 surface transitions.
//! No protocol IDs, handles, native operations or allocation live in this ledger.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SurfacePhase {
    Absent,
    Created,
    Configured,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SurfaceEvent {
    Created,
    Configured,
    Destroyed,
}

// A native draw has at most MAX_RETRIES recovery attempts. Each can emit at
// most Destroy/Create/Configure; leave additional room for future changes.
// Overflow is explicitly reported, never interpreted as an acknowledgement.
const EVENTS: usize = 64;

pub(crate) struct SurfaceBatch {
    events: [SurfaceEvent; EVENTS],
    length: usize,
    pub(crate) lost: u64,
    pub(crate) phase: SurfacePhase,
}
impl SurfaceBatch {
    pub(crate) fn events(&self) -> &[SurfaceEvent] {
        &self.events[..self.length]
    }
}

/// The latest acknowledged stage is maintained even for legacy windows; the
/// transition ledger is disabled unless an SDK graph adopts the window.
pub(crate) struct SurfaceTrace {
    phase: SurfacePhase,
    recording: bool,
    events: [SurfaceEvent; EVENTS],
    length: usize,
    lost: u64,
}
impl SurfaceTrace {
    pub(crate) const fn new() -> Self {
        Self {
            phase: SurfacePhase::Absent,
            recording: false,
            events: [SurfaceEvent::Created; EVENTS],
            length: 0,
            lost: 0,
        }
    }
    pub(crate) fn begin(&mut self) -> SurfacePhase {
        self.recording = true;
        self.length = 0;
        self.lost = 0;
        self.phase
    }
    pub(crate) fn end(&mut self) {
        self.recording = false;
        self.length = 0;
        self.lost = 0;
    }
    /// Call only after the actual matching authenticated RESULT was accepted.
    pub(crate) fn acknowledged(&mut self, event: SurfaceEvent) {
        self.phase = match event {
            SurfaceEvent::Created => SurfacePhase::Created,
            SurfaceEvent::Configured => SurfacePhase::Configured,
            SurfaceEvent::Destroyed => SurfacePhase::Absent,
        };
        if self.recording {
            if self.length < EVENTS {
                self.events[self.length] = event;
                self.length += 1;
            } else {
                self.lost = self.lost.saturating_add(1);
            }
        }
    }
    pub(crate) fn drain(&mut self) -> SurfaceBatch {
        let batch = SurfaceBatch {
            events: self.events,
            length: self.length,
            lost: self.lost,
            phase: self.phase,
        };
        self.length = 0;
        self.lost = 0;
        batch
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_snapshot_then_exact_recreation_sequence() {
        let mut trace = SurfaceTrace::new();
        assert_eq!(trace.begin(), SurfacePhase::Absent);
        trace.end();
        trace.acknowledged(SurfaceEvent::Created);
        trace.acknowledged(SurfaceEvent::Configured);
        assert!(trace.drain().events().is_empty());
        assert_eq!(trace.begin(), SurfacePhase::Configured);
        for event in [SurfaceEvent::Destroyed, SurfaceEvent::Created, SurfaceEvent::Configured] {
            trace.acknowledged(event);
        }
        let batch = trace.drain();
        assert_eq!(batch.events(), &[SurfaceEvent::Destroyed, SurfaceEvent::Created, SurfaceEvent::Configured]);
        assert_eq!(batch.phase, SurfacePhase::Configured);
        assert_eq!(batch.lost, 0);
        assert!(trace.drain().events().is_empty());
        trace.end();
        trace.acknowledged(SurfaceEvent::Destroyed);
        assert_eq!(trace.begin(), SurfacePhase::Absent);
    }

    #[test]
    fn overflow_reports_gap_and_latest_ack_without_inventing_destroy() {
        let mut trace = SurfaceTrace::new();
        trace.begin();
        for _ in 0..EVENTS { trace.acknowledged(SurfaceEvent::Configured); }
        trace.acknowledged(SurfaceEvent::Destroyed);
        let batch = trace.drain();
        assert_eq!(batch.events().len(), EVENTS);
        assert!(batch.events().iter().all(|e| *e == SurfaceEvent::Configured));
        assert_eq!(batch.lost, 1);
        assert_eq!(batch.phase, SurfacePhase::Absent);
        assert_eq!(trace.drain().lost, 0);
    }
}
