//! Smoke-only queue residence measurements with one shared HPET timebase.
use super::scheduler_profile::{latency_bucket, pipeline_active, LATENCY_BUCKETS};
use crate::{
    clock, cpu,
    sync::{IrqSafeSpinLock, SpinLock},
    syscall::{EIO, ESRCH},
};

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

pub(crate) enum IpcCopy {
    FromUser,
    ToUser,
}

#[derive(Clone, Copy, Default)]
struct Copies {
    messages: u64,
    bytes: u64,
}

#[repr(align(64))]
struct CpuCopies(SpinLock<[Copies; 2]>);

static IPC_COPIES: [CpuCopies; cpu::CPU_CAPACITY] =
    [const { CpuCopies(SpinLock::new([Copies { messages: 0, bytes: 0 }; 2])) }; cpu::CPU_CAPACITY];

/// Count ordinary IPC payload copies across the userspace boundary.
pub(crate) fn ipc_copy(direction: IpcCopy, bytes: usize) {
    if !pipeline_active() {
        return;
    }
    let mut cpu = IPC_COPIES[cpu::index()].0.lock();
    if pipeline_active() {
        let copy = &mut cpu[direction as usize];
        copy.messages += 1;
        copy.bytes += bytes as u64;
    }
}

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
    let mut totals = [Copies::default(); 2];
    for cpu in &IPC_COPIES {
        for (total, sample) in totals.iter_mut().zip(cpu.0.lock().iter()) {
            total.messages += sample.messages;
            total.bytes += sample.bytes;
        }
    }
    let [from_user, to_user] = totals;
    crate::serial::write_record(|writer| {
        let _ = write!(
            writer,
            "[IPC-COPY] from_user_messages={} from_user_bytes={} to_user_messages={} to_user_bytes={}\r\n",
            from_user.messages, from_user.bytes, to_user.messages, to_user.bytes,
        );
    });
    let _ = report_rss();
}

pub(crate) fn report_rss() -> i64 {
    let snapshot = super::with_current_process(|process| {
        let space = process.address_space()?;
        Some((process.pid.0, space.resident_user_pages()))
    }).flatten();
    let Some((pid, result)) = snapshot else {
        return ESRCH;
    };
    let free = crate::memory::pmm::get_pmm().map(|pmm| pmm.available_memory());
    let ok = result.is_ok() && free.is_some();
    crate::serial::write_record(|writer| match (result, free) {
        (Ok(rss), Some(free)) => {
            let _ = write!(writer,
                "[USER-RSS] pid={} owned={} borrowed={} inaccessible={} page_tables={} pmm_free_bytes={}\r\n",
                pid, rss.owned, rss.borrowed, rss.inaccessible, rss.page_tables, free,
            );
        }
        (Err(error), _) => {
            let _ = write!(writer, "[USER-RSS] pid={} error={:?}\r\n", pid, error);
        }
        (Ok(_), None) => {
            let _ = write!(writer, "[USER-RSS] pid={} error=missing_pmm\r\n", pid);
        }
    });
    if ok { 0 } else { EIO }
}
