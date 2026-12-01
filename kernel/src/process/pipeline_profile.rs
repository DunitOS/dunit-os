//! Smoke-only queue residence measurements with one shared HPET timebase.
use super::scheduler_profile::{latency_bucket, pipeline_active, LATENCY_BUCKETS};
use crate::{clock, sync::IrqSafeSpinLock};

#[derive(Clone, Copy)]
struct Sample {
    depth: usize,
    dropped: u64,
    total: u64,
    max: u64,
    buckets: [u64; LATENCY_BUCKETS],
}

pub(crate) struct Queue(IrqSafeSpinLock<Sample>);

impl Queue {
    const fn new() -> Self {
        Self(IrqSafeSpinLock::new(Sample {
            depth: 0,
            dropped: 0,
            total: 0,
            max: 0,
            buckets: [0; LATENCY_BUCKETS],
        }))
    }

    pub(crate) fn pushed(&self, depth: usize) -> u64 {
        if !pipeline_active() {
            return 0;
        }
        let mut sample = self.0.lock();
        if !pipeline_active() {
            return 0;
        }
        sample.depth = sample.depth.max(depth);
        clock::monotonic_ns()
    }

    pub(crate) fn dropped(&self) {
        if pipeline_active() {
            let mut sample = self.0.lock();
            if pipeline_active() {
                sample.dropped += 1;
            }
        }
    }

    pub(crate) fn popped(&self, stamp: u64) {
        if stamp == 0 || !pipeline_active() {
            return;
        }
        let ns = clock::monotonic_ns().saturating_sub(stamp);
        let mut sample = self.0.lock();
        if pipeline_active() {
            sample.total += ns;
            sample.max = sample.max.max(ns);
            sample.buckets[latency_bucket(ns)] += 1;
        }
    }
}

pub(crate) static KEYBOARD: Queue = Queue::new();
pub(crate) static POINTER: Queue = Queue::new();
pub(crate) static IPC: Queue = Queue::new();

pub(super) fn report() {
    for (name, queue) in [
        ("keyboard", &KEYBOARD),
        ("pointer", &POINTER),
        ("ipc", &IPC),
    ] {
        let sample = *queue.0.lock();
        crate::serial::write_record(|writer| {
            let _ = write!(
                writer,
                "[PIPELINE] queue={} depth_max={} overflow={} total_ns={} max_ns={} bins=",
                name, sample.depth, sample.dropped, sample.total, sample.max,
            );
            for (index, count) in sample.buckets.iter().enumerate() {
                if index != 0 {
                    let _ = writer.write_str(",");
                }
                let _ = write!(writer, "{}", count);
            }
            let _ = writer.write_str("\r\n");
        });
    }
}
