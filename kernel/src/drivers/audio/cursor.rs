//! Extend the hardware's cyclic playback position without treating isolated
//! invalid samples or small backward jumps as complete buffer revolutions.

use super::{CHANNELS, RATE};

pub(super) const FRAME_BYTES: usize = CHANNELS * core::mem::size_of::<i16>();
pub(super) const PERIOD: usize = 4096;
pub(super) const PERIODS: usize = 32;
pub(super) const RING: usize = PERIOD * PERIODS;
pub(super) const SAFE_LEAD: usize = 2 * PERIOD;
const BYTES_PER_SECOND: u64 = (RATE * FRAME_BYTES) as u64;
const MAX_OBSERVATION_NS: u64 = (RING - SAFE_LEAD) as u64 * 1_000_000_000 / BYTES_PER_SECOND;

#[derive(Clone, Copy, Debug)]
enum PositionSource {
    Dma,
    Link,
}

#[derive(Debug)]
pub(super) struct Cursor {
    source: Option<PositionSource>,
    offset: usize,
    last_progress_ns: u64,
}

impl Cursor {
    pub(super) fn new(now: u64) -> Self {
        Self {
            source: None,
            offset: 0,
            last_progress_ns: now,
        }
    }

    pub(super) fn observe(&mut self, dma: usize, link: usize, now: u64) -> Option<usize> {
        let elapsed = now.saturating_sub(self.last_progress_ns);
        // Once nearly a ring has elapsed without progress, a modulo position
        // cannot establish which data the device has already consumed.
        if elapsed >= MAX_OBSERVATION_NS {
            return None;
        }
        // Allow batching by the controller and quantization by the PIT clock.
        let limit = (elapsed * BYTES_PER_SECOND / 1_000_000_000) as usize + SAFE_LEAD;
        let distance = |raw| self.distance(raw, limit);
        let advance = match self.source {
            Some(PositionSource::Dma) => distance(dma).unwrap_or(0),
            Some(PositionSource::Link) => distance(link).unwrap_or(0),
            None => {
                if let Some(n) = distance(dma).filter(|&n| n > 0) {
                    self.source = Some(PositionSource::Dma);
                    n
                } else if let Some(n) = distance(link).filter(|&n| n >= PERIOD) {
                    // Allow one period for controllers that batch updates to
                    // the position buffer, then fall back to LPIB if needed.
                    self.source = Some(PositionSource::Link);
                    n
                } else {
                    0
                }
            }
        };
        if advance != 0 {
            self.last_progress_ns = now;
            self.offset = (self.offset + advance) % RING;
        }
        Some(advance)
    }

    fn distance(&self, raw: usize, limit: usize) -> Option<usize> {
        if raw > RING {
            return None;
        }
        // A read at the boundary may observe CBL. Retire whole frames only.
        let offset = raw / FRAME_BYTES * FRAME_BYTES;
        let advance = (offset + RING - self.offset) % RING;
        (advance <= limit).then_some(advance)
    }
}
