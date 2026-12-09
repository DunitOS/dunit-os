//! Sample selected IPC, VM and bulk I/O paths on HPET smoke runs.
use crate::process::scheduler_profile::local_ticks;
use crate::sync::{irq_off_probe::Probe, SpinLock, SpinLockGuard};
use crate::{clock, cpu, syscall::Syscall};
use core::ops::{Deref, DerefMut};
use core::sync::atomic::{
    AtomicU64, AtomicU8,
    Ordering::{AcqRel, Acquire, Relaxed},
};

const SAMPLE_PERIOD: u64 = 31;
const ACTIVE: u8 = 1;
static SESSION: AtomicU8 = AtomicU8::new(0);

#[derive(Clone, Copy)]
pub(crate) enum Kind {
    Inbox,
    SharedRegistry,
    InlineSend,
    InlineReceive,
    AttachSend,
    AttachReceive,
    SharedCreate,
    SharedMap,
    Unmap,
    BulkRead,
    BulkWrite,
    Fsync,
    AhciTransfer,
    VirtioTransfer,
}

const KINDS: &[(Kind, &str)] = &[
    (Kind::Inbox, "inbox"),
    (Kind::SharedRegistry, "shared_registry"),
    (Kind::InlineSend, "inline_send"),
    (Kind::InlineReceive, "inline_receive"),
    (Kind::AttachSend, "attach_send"),
    (Kind::AttachReceive, "attach_receive"),
    (Kind::SharedCreate, "shared_create"),
    (Kind::SharedMap, "shared_map"),
    (Kind::Unmap, "unmap"),
    (Kind::BulkRead, "bulk_read"),
    (Kind::BulkWrite, "bulk_write"),
    (Kind::Fsync, "fsync"),
    (Kind::AhciTransfer, "ahci_transfer"),
    (Kind::VirtioTransfer, "virtio_transfer"),
];

struct Interval {
    total: AtomicU64,
    max: AtomicU64,
}

impl Interval {
    const fn new() -> Self {
        Self {
            total: AtomicU64::new(0),
            max: AtomicU64::new(0),
        }
    }

    fn record(&self, ns: u64) {
        self.total.fetch_add(ns, Relaxed);
        self.max.fetch_max(ns, Relaxed);
    }
}

#[repr(align(64))]
struct Sample {
    attempts: AtomicU64,
    count: AtomicU64,
    contended: AtomicU64,
    wait: Interval,
    duration: Interval,
    irq_count: AtomicU64,
    irq_max_ns: AtomicU64,
}

impl Sample {
    const fn new() -> Self {
        Self {
            attempts: AtomicU64::new(0),
            count: AtomicU64::new(0),
            contended: AtomicU64::new(0),
            wait: Interval::new(),
            duration: Interval::new(),
            irq_count: AtomicU64::new(0),
            irq_max_ns: AtomicU64::new(0),
        }
    }

    fn select(kind: Kind) -> Option<&'static Self> {
        if SESSION.load(Acquire) != ACTIVE {
            return None;
        }
        let sample = &SAMPLES[cpu::index()][kind as usize];
        (sample.attempts.fetch_add(1, Relaxed) % SAMPLE_PERIOD == 0).then_some(sample)
    }
}

static SAMPLES: [[Sample; KINDS.len()]; cpu::CPU_CAPACITY] =
    [const { [const { Sample::new() }; KINDS.len()] }; cpu::CPU_CAPACITY];

struct LockSample {
    sample: &'static Sample,
    started: u64,
    acquired: u64,
    contended: bool,
}

impl Drop for LockSample {
    fn drop(&mut self) {
        let finished = local_ticks();
        self.sample.duration.record(finished - self.acquired);
        self.sample.wait.record(self.acquired - self.started);
        self.sample
            .contended
            .fetch_add(u64::from(self.contended), Relaxed);
        self.sample.count.fetch_add(1, Relaxed);
    }
}

pub(crate) struct Guard<'a, T> {
    // Unlock before publishing the sample so the counters never extend the hold.
    guard: SpinLockGuard<'a, T>,
    _sample: Option<LockSample>,
}

impl<T> Deref for Guard<'_, T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.guard
    }
}

impl<T> DerefMut for Guard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.guard
    }
}

pub(crate) fn lock<T>(lock: &SpinLock<T>, kind: Kind) -> Guard<'_, T> {
    let Some(sample) = Sample::select(kind) else {
        return Guard {
            guard: lock.lock(),
            _sample: None,
        };
    };
    let started = local_ticks();
    let (guard, contended) = match lock.try_lock() {
        Some(guard) => (guard, false),
        None => (lock.lock(), true),
    };
    let acquired = local_ticks();
    Guard {
        guard,
        _sample: Some(LockSample {
            sample,
            started,
            acquired,
            contended,
        }),
    }
}

pub(crate) struct Call {
    sample: &'static Sample,
    started: u64,
    irq: Option<Probe>,
}

impl Call {
    pub(crate) fn begin(syscall: &Syscall, bytes: u64) -> Option<Self> {
        let kind = match syscall {
            Syscall::SendMessage => Kind::InlineSend,
            Syscall::ReceiveMessage | Syscall::ReceiveMessageFrom => Kind::InlineReceive,
            Syscall::IpcSendHandle | Syscall::IpcSendFd => Kind::AttachSend,
            Syscall::IpcReceiveHandle | Syscall::IpcReceiveFd => Kind::AttachReceive,
            Syscall::HandleCreateShared => Kind::SharedCreate,
            Syscall::HandleMap => Kind::SharedMap,
            Syscall::Munmap => Kind::Unmap,
            Syscall::Read if bytes >= 16 * 1024 => Kind::BulkRead,
            Syscall::Write if bytes >= 16 * 1024 => Kind::BulkWrite,
            Syscall::Fsync => Kind::Fsync,
            _ => return None,
        };
        Some(Self {
            sample: Sample::select(kind)?,
            started: clock::monotonic_ns(),
            irq: Probe::begin(),
        })
    }
}

impl Drop for Call {
    fn drop(&mut self) {
        self.sample
            .duration
            .record(clock::monotonic_ns() - self.started);
        if let Some(probe) = self.irq.take() {
            let (count, max_ns) = probe.finish();
            self.sample.irq_count.fetch_add(count, Relaxed);
            self.sample.irq_max_ns.fetch_max(max_ns, Relaxed);
        }
        self.sample.count.fetch_add(1, Relaxed);
    }
}

pub(crate) fn begin() -> i64 {
    if !clock::is_high_resolution() {
        return crate::syscall::EOPNOTSUPP;
    }
    SESSION
        .compare_exchange(0, ACTIVE, AcqRel, Acquire)
        .map_or(crate::syscall::EAGAIN, |_| 0)
}

pub(crate) fn report() -> i64 {
    if SESSION
        .compare_exchange(ACTIVE, 2, AcqRel, Acquire)
        .is_err()
    {
        return crate::syscall::EAGAIN;
    }
    // The caller drains its lanes before requesting the report.
    for (cpu, samples) in SAMPLES.iter().enumerate() {
        for &(kind, name) in KINDS {
            let sample = &samples[kind as usize];
            let count = sample.count.load(Relaxed);
            if count == 0 {
                continue;
            }
            let unit = match kind {
                Kind::Inbox | Kind::SharedRegistry | Kind::AhciTransfer | Kind::VirtioTransfer => {
                    "tsc"
                }
                _ => "ns",
            };
            crate::serial::write_record(|writer| {
                let _ = write!(writer,
                    "[IO-PROFILE] cpu={cpu} scope={name} unit={unit} attempts={} samples={count} contended={} wait={} wait_max={} elapsed={} elapsed_max={} irq_count={} irq_max_ns={}\r\n",
                    sample.attempts.load(Relaxed), sample.contended.load(Relaxed),
                    sample.wait.total.load(Relaxed), sample.wait.max.load(Relaxed),
                    sample.duration.total.load(Relaxed), sample.duration.max.load(Relaxed),
                    sample.irq_count.load(Relaxed), sample.irq_max_ns.load(Relaxed),
                );
            });
        }
    }
    0
}
