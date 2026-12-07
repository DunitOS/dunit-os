//! Absolute WaitSet timer delivery and IRQ counts on the terminal smoke image.
use super::{join, now, require, Stack, MS, STACK_BYTES};
use alloc::format;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use libdunit::wait_set::{wait, Event, Interest, ELAPSED};

const WORKERS: usize = 4;
const MAX_SAMPLED_CPUS: usize = 8;
const TRIALS: usize = 6;
const WAITS: usize = 16;
const DELAYS_MS: [u64; 4] = [13, 17, 23, 29];
const WAKE_LIMIT_NS: u64 = 500 * MS;
static mut STACKS: [Stack; WORKERS] = [const { Stack([0; STACK_BYTES]) }; WORKERS];
static STOP: AtomicBool = AtomicBool::new(false);
static PROGRESS: [AtomicU64; WORKERS] = [const { AtomicU64::new(0) }; WORKERS];

struct Snapshot {
    ns: u64,
    pit: u64,
    lapic: [u64; MAX_SAMPLED_CPUS],
}

impl Snapshot {
    fn take(cpus: usize) -> Self {
        let ns = now();
        let pit = irq_count(0);
        let mut lapic = [0; MAX_SAMPLED_CPUS];
        for (cpu, count) in lapic[..cpus].iter_mut().enumerate() {
            *count = irq_count(cpu + 1);
        }
        Self { ns, pit, lapic }
    }
}

fn irq_count(counter: usize) -> u64 {
    // Private smoke selector: 0 counts PIT IRQ0, 1..=cpus count LAPIC timers.
    let result = libdunit::syscall2(libdunit::SYSCALL_DEBUG_LOG, 11, counter);
    require(result >= 0, "timer IRQ counter");
    result as u64
}

fn wait_until(deadline: u64, token: u64, timeout: u64) -> u64 {
    let mut event = [Event::default()];
    let result = wait(&[Interest::timer(deadline, token)], &mut event, timeout);
    let resumed = now();
    require(
        result == Ok(1)
            && event[0]
                == Event {
                    token,
                    events: ELAPSED,
                    reserved: 0,
                    data: 0,
                },
        "deadline event",
    );
    require(resumed >= deadline, "early deadline wake");
    require(resumed - deadline < WAKE_LIMIT_NS, "missed deadline wake");
    resumed - deadline
}

extern "C" fn worker(index: usize) -> ! {
    let mut value = index as u64;
    while !STOP.load(Ordering::Acquire) {
        // Stay runnable between chunks to exercise timer preemption.
        for _ in 0..4096 {
            value = core::hint::black_box(value.wrapping_mul(1664525).wrapping_add(1013904223));
        }
        PROGRESS[index].fetch_add(1, Ordering::Relaxed);
    }
    libdunit::thread_exit(0)
}

fn progress() -> [u64; WORKERS] {
    core::array::from_fn(|index| PROGRESS[index].load(Ordering::Relaxed))
}

struct Trial<const N: usize> {
    before: Snapshot,
    after: Snapshot,
    overshoot: [u64; N],
    work: [u64; WORKERS],
}

impl<const N: usize> Trial<N> {
    fn measure(cpus: usize, delays_ms: [u64; N]) -> Self {
        let before_work = progress();
        let before = Snapshot::take(cpus);
        let overshoot = core::array::from_fn(|i| {
            let delay = delays_ms[i] * MS;
            wait_until(now() + delay, i as u64 + 1, delay + WAKE_LIMIT_NS)
        });
        let after = Snapshot::take(cpus);
        let after_work = progress();
        Self {
            before,
            after,
            overshoot,
            work: core::array::from_fn(|i| after_work[i] - before_work[i]),
        }
    }

    fn report(&self, scene: &str, index: usize, cpus: usize) {
        let lapic: [u64; MAX_SAMPLED_CPUS] =
            core::array::from_fn(|i| self.after.lapic[i] - self.before.lapic[i]);
        let record = format!(
            "[DEADLINE] {{\"scene\":\"{scene}\",\"trial\":{index},\"span_ns\":{},\"pit\":{},\"lapic\":{:?},\"worker_chunks\":{:?},\"overshoot_ns\":{:?}}}\n",
            self.after.ns - self.before.ns,
            self.after.pit - self.before.pit,
            &lapic[..cpus],
            self.work,
            self.overshoot,
        );
        require(
            libdunit::write_stdout(&record) == record.len() as isize,
            "deadline record",
        );
    }
}

pub(super) fn run_idle(cpus: usize) {
    require((1..=MAX_SAMPLED_CPUS).contains(&cpus), "idle CPU count");
    Trial::measure(cpus, [1003]).report("idle", 0, cpus);
    libdunit::println("[DEADLINE] idle wait delivered");
}

pub(super) fn run(cpus: usize) {
    require((1..=WORKERS).contains(&cpus), "deadline CPU count");
    let idle = Trial::measure(cpus, [1003]);
    let delays = core::array::from_fn::<_, WAITS, _>(|i| DELAYS_MS[i % DELAYS_MS.len()]);
    let quiet: [Trial<WAITS>; TRIALS] = core::array::from_fn(|_| Trial::measure(cpus, delays));

    let tids: [u32; WORKERS] = core::array::from_fn(|i| {
        let stacks = core::ptr::addr_of_mut!(STACKS).cast::<Stack>();
        let top = unsafe { stacks.add(i).cast::<u8>().add(STACK_BYTES) };
        let tid = libdunit::thread_create(worker, top, i);
        require(tid > 0, "create deadline worker");
        tid as u32
    });
    let startup = now();
    while progress().contains(&0) {
        require(
            now() - startup < WAKE_LIMIT_NS,
            "deadline workers failed to start",
        );
        libdunit::sleep_ms(1);
    }
    let loaded: [Trial<WAITS>; TRIALS] = core::array::from_fn(|_| Trial::measure(cpus, delays));
    STOP.store(true, Ordering::Release);
    for tid in tids {
        join(tid);
    }

    idle.report("idle", 0, cpus);
    for (index, trial) in quiet.iter().enumerate() {
        trial.report("quiet", index, cpus);
    }
    for (index, trial) in loaded.iter().enumerate() {
        require(
            !trial.work.contains(&0),
            "worker stalled during deadline trial",
        );
        trial.report("loaded", index, cpus);
    }
    libdunit::println("[DEADLINE] all waits delivered and workers joined");
}
