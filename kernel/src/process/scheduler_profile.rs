//! Opt-in scheduler measurements in smoke kernels. Counters are CPU-local
//! and the report closes the measurement window before copying them out.
use crate::{
    clock, cpu,
    sync::SpinLock,
    syscall::{EAGAIN, EOPNOTSUPP},
};
use core::sync::atomic::{
    AtomicU64, AtomicU8,
    Ordering::{AcqRel, Acquire, Relaxed},
};

const NOT_STARTED: u8 = 0;
const ACTIVE: u8 = 1;
const FINISHED: u8 = 2;
const PIPELINE_ACTIVE: u8 = 3;
const QUEUE_SAMPLE_PERIOD: u64 = 16;
pub(super) const LATENCY_BUCKETS: usize = 21;

static SESSION: AtomicU8 = AtomicU8::new(NOT_STARTED);

#[derive(Clone, Copy, Default)]
pub(super) struct TaskSample {
    pub(super) woke_at: Option<u64>,
    pub(super) last_cpu: Option<usize>,
}

#[derive(Clone, Copy)]
struct Sample {
    runs: u64,
    migrations: u64,
    hal_tsc: u64,
    queue_samples: u64,
    contended: u64,
    wait_tsc: u64,
    wait_max_tsc: u64,
    hold_tsc: u64,
    hold_max_tsc: u64,
    depth_max: usize,
    wake_max_ns: u64,
    wake: [u64; LATENCY_BUCKETS],
}

impl Sample {
    const fn new() -> Self {
        Self {
            runs: 0,
            migrations: 0,
            hal_tsc: 0,
            queue_samples: 0,
            contended: 0,
            wait_tsc: 0,
            wait_max_tsc: 0,
            hold_tsc: 0,
            hold_max_tsc: 0,
            depth_max: 0,
            wake_max_ns: 0,
            wake: [0; LATENCY_BUCKETS],
        }
    }
}

#[repr(align(64))]
struct CpuSample {
    queue_attempts: AtomicU64,
    counters: SpinLock<Sample>,
}

static SAMPLES: [CpuSample; cpu::CPU_CAPACITY] = [const {
    CpuSample {
        queue_attempts: AtomicU64::new(0),
        counters: SpinLock::new(Sample::new()),
    }
}; cpu::CPU_CAPACITY];

pub(super) fn active() -> bool {
    matches!(SESSION.load(Acquire), ACTIVE | PIPELINE_ACTIVE)
}

pub(super) fn pipeline_active() -> bool {
    SESSION.load(Acquire) == PIPELINE_ACTIVE
}

// Bucket 0 is below 1 us. Each subsequent bucket doubles the bound.
pub(super) fn latency_bucket(ns: u64) -> usize {
    let bucket = (u64::BITS - (ns / 1_000).leading_zeros()) as usize;
    bucket.min(LATENCY_BUCKETS - 1)
}

pub(super) fn stamp() -> Option<u64> {
    active().then(clock::monotonic_ns)
}

// TSC samples bracket work on one CPU. Wake timestamps cross CPUs and
// therefore use the validated global clock instead.
pub(crate) fn local_ticks() -> u64 {
    let (lo, hi): (u32, u32);
    unsafe {
        core::arch::asm!(
            "lfence", "rdtsc", "lfence",
            out("eax") lo, out("edx") hi, options(nostack, preserves_flags),
        );
    }
    (u64::from(hi) << 32) | u64::from(lo)
}

pub(super) fn queue_stamp() -> Option<u64> {
    if !active() {
        return None;
    }
    let attempt = SAMPLES[cpu::index()].queue_attempts.fetch_add(1, Relaxed);
    (attempt % QUEUE_SAMPLE_PERIOD == 0).then(local_ticks)
}

pub(super) fn record_queue(started: u64, acquired: u64, contended: bool, depth: usize) {
    let finished = local_ticks();
    let mut counters = SAMPLES[cpu::index()].counters.lock();
    if active() {
        let wait = acquired.saturating_sub(started);
        let hold = finished.saturating_sub(acquired);
        counters.queue_samples += 1;
        counters.contended += u64::from(contended);
        counters.wait_tsc += wait;
        counters.wait_max_tsc = counters.wait_max_tsc.max(wait);
        counters.hold_tsc += hold;
        counters.hold_max_tsc = counters.hold_max_tsc.max(hold);
        counters.depth_max = counters.depth_max.max(depth);
    }
}

pub(super) struct RunSample {
    task: TaskSample,
    wake_ns: Option<u64>,
    started: u64,
}

impl RunSample {
    pub(super) fn start(task: TaskSample) -> Option<Self> {
        active().then(|| Self {
            task,
            wake_ns: task
                .woke_at
                .map(|wake| clock::monotonic_ns().saturating_sub(wake)),
            started: local_ticks(),
        })
    }

    pub(super) fn finish(self) {
        let finished = local_ticks();
        let cpu_id = cpu::index();
        let mut counters = SAMPLES[cpu_id].counters.lock();
        if active() {
            counters.runs += 1;
            counters.migrations += u64::from(self.task.last_cpu.is_some_and(|last| last != cpu_id));
            counters.hal_tsc += finished.saturating_sub(self.started);
            if let Some(latency) = self.wake_ns {
                counters.wake[latency_bucket(latency)] += 1;
                counters.wake_max_ns = counters.wake_max_ns.max(latency);
            }
        }
    }
}

pub(crate) fn begin() -> i64 {
    begin_session(ACTIVE)
}

pub(crate) fn begin_pipeline() -> i64 {
    begin_session(PIPELINE_ACTIVE)
}

fn begin_session(mode: u8) -> i64 {
    if !clock::is_high_resolution() {
        return EOPNOTSUPP;
    }
    match SESSION.compare_exchange(NOT_STARTED, mode, AcqRel, Acquire) {
        Ok(_) => 0,
        Err(_) => EAGAIN,
    }
}

pub(crate) fn report() -> i64 {
    let mode = SESSION.load(Acquire);
    if !matches!(mode, ACTIVE | PIPELINE_ACTIVE)
        || SESSION.compare_exchange(mode, FINISHED, AcqRel, Acquire).is_err()
    {
        return EAGAIN;
    }
    if mode == PIPELINE_ACTIVE {
        super::pipeline_profile::report();
    }
    for (index, cpu) in SAMPLES.iter().enumerate() {
        let sample = *cpu.counters.lock();
        if sample.runs == 0 && sample.queue_samples == 0 {
            continue;
        }
        crate::serial::write_record(|writer| {
            let _ = write!(writer,
                "[SCHED-PROFILE] cpu={} runs={} migrations={} hal_tsc={} queue_attempts={} queue_samples={} contended={} wait_tsc={} wait_max_tsc={} hold_tsc={} hold_max_tsc={} depth_max={} wake_max_ns={} wake_bins=",
                index, sample.runs, sample.migrations, sample.hal_tsc,
                cpu.queue_attempts.load(Relaxed), sample.queue_samples, sample.contended,
                sample.wait_tsc, sample.wait_max_tsc, sample.hold_tsc, sample.hold_max_tsc,
                sample.depth_max, sample.wake_max_ns,
            );
            for (bucket, count) in sample.wake.iter().enumerate() {
                if bucket != 0 {
                    let _ = writer.write_str(",");
                }
                let _ = write!(writer, "{}", count);
            }
            let _ = writer.write_str("\r\n");
        });
    }
    0
}
