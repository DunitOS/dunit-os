//! HPET measurements of outer Rust IRQ guards on the calling CPU.
use core::marker::PhantomData;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

struct Sample {
    active: AtomicBool,
    count: AtomicU64,
    max_ns: AtomicU64,
}

static SAMPLES: [Sample; crate::cpu::CPU_CAPACITY] = [const {
    Sample {
        active: AtomicBool::new(false),
        count: AtomicU64::new(0),
        max_ns: AtomicU64::new(0),
    }
}; crate::cpu::CPU_CAPACITY];

fn local() -> &'static Sample {
    &SAMPLES[crate::cpu::index()]
}

pub(crate) struct Probe {
    sample: &'static Sample,
    _cpu_bound: PhantomData<*mut ()>,
}

impl Probe {
    pub(crate) fn begin() -> Option<Self> {
        if !crate::clock::is_high_resolution() || !super::interrupts_enabled() {
            return None;
        }
        let sample = local();
        if sample.active.load(Relaxed) {
            return None;
        }
        sample.count.store(0, Relaxed);
        sample.max_ns.store(0, Relaxed);
        sample.active.store(true, Relaxed);
        Some(Self { sample, _cpu_bound: PhantomData })
    }

    pub(crate) fn finish(self) -> (u64, u64) {
        (self.sample.count.load(Relaxed), self.sample.max_ns.load(Relaxed))
    }
}

impl Drop for Probe {
    fn drop(&mut self) {
        self.sample.active.store(false, Relaxed);
    }
}

pub(super) fn start_guard() -> Option<u64> {
    local().active.load(Relaxed).then(crate::clock::monotonic_ns)
}

pub(super) fn finish_guard(started_ns: u64) {
    let elapsed = crate::clock::monotonic_ns().saturating_sub(started_ns);
    let sample = local();
    sample.count.fetch_add(1, Relaxed);
    sample.max_ns.fetch_max(elapsed, Relaxed);
}
