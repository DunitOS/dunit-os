//! Shared AP startup state: atomics name the exact ownership/publication
//! edges rather than relying on C volatile/plain shared accesses.
use core::sync::atomic::{AtomicU32, AtomicU64, Ordering::*};
#[repr(C, align(64))]
pub(super) struct CpuSlot {
    pub apic: AtomicU64,
    pub ready: AtomicU64,
    pub request: AtomicU64,
    pub ack: AtomicU64,
    pub ticks: AtomicU64,
    pub work: AtomicU64,
    pub clock: AtomicU64,
    pub timer_period: AtomicU64,
}
impl CpuSlot {
    pub const fn new() -> Self {
        Self {
            apic: AtomicU64::new(0),
            ready: AtomicU64::new(0),
            request: AtomicU64::new(0),
            ack: AtomicU64::new(0),
            ticks: AtomicU64::new(0),
            work: AtomicU64::new(0),
            clock: AtomicU64::new(0),
            timer_period: AtomicU64::new(0),
        }
    }
}
#[repr(C, align(64))]
struct ProbeSlot {
    ready: AtomicU64,
    done: AtomicU64,
}
impl ProbeSlot {
    const fn new() -> Self {
        Self {
            ready: AtomicU64::new(0),
            done: AtomicU64::new(0),
        }
    }
}
const _: () = {
    assert!(core::mem::size_of::<CpuSlot>() == 64);
    assert!(core::mem::size_of::<ProbeSlot>() == 64);
};

pub(super) struct Probe<const N: usize> {
    slots: [ProbeSlot; N],
    requested: AtomicU32,
    gate: AtomicU32,
}
impl<const N: usize> Probe<N> {
    pub const fn new() -> Self {
        Self {
            slots: [const { ProbeSlot::new() }; N],
            requested: AtomicU32::new(0),
            gate: AtomicU32::new(0),
        }
    }
    /// A one-shot BSP admission; it is never reopened after an abort or run.
    pub fn request(&self) -> bool {
        self.requested.swap(1, AcqRel) == 0
    }
    pub fn enter(&self, cpu: usize) -> bool {
        cpu != 0
            && cpu < N
            && self.requested.load(Acquire) != 0
            && self.slots[cpu].ready.swap(1, AcqRel) == 0
    }
    pub fn ready(&self, count: usize) -> bool {
        (1..count).all(|n| self.slots[n].ready.load(Acquire) != 0)
    }
    pub fn gate(&self) -> u32 {
        self.gate.load(Acquire)
    }
    pub fn launch(&self) {
        self.gate.store(1, Release);
    }
    pub fn abort(&self) {
        self.gate.store(2, Release);
    }
    pub fn finish(&self, cpu: usize) {
        self.slots[cpu].done.store(1, Release);
    }
    pub fn done(&self, count: usize) -> bool {
        (1..count).all(|n| self.slots[n].done.load(Acquire) != 0)
    }
}
/// Validate the entire loader topology before publishing even one AP. Preserve
/// firmware order for all non-BSP slots. Invalid duplicate/missing BSP entries
/// must not leave a partially launched set or index outside permanent stacks.
pub(super) fn prepare_ids(ids: &[u32], bsp: u32, x2: bool) -> bool {
    !ids.is_empty()
        && ids.iter().filter(|&&id| id == bsp).count() == 1
        && ids
            .iter()
            .enumerate()
            .all(|(i, &id)| (x2 || id <= 255) && !ids[..i].contains(&id))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn topology_is_validated_before_ap_publication() {
        assert!(prepare_ids(&[2, 0, 9], 0, false));
        assert!(prepare_ids(&[1, 556], 1, true));
        for invalid in [&[][..], &[1, 2], &[0, 0], &[0, 3, 3], &[0, 256]] {
            assert!(!prepare_ids(invalid, 0, false));
        }
    }
    #[test]
    fn one_shot_rendezvous_abort_prevents_work() {
        let p = Probe::<4>::new();
        assert!(!p.enter(1));
        assert!(p.request());
        assert!(!p.request());
        assert!(p.enter(1));
        assert!(!p.enter(1));
        assert!(!p.ready(4));
        p.abort();
        assert_eq!(p.gate(), 2);
        assert!(p.enter(2));
        assert_eq!(p.gate(), 2);
        p.finish(1);
        p.finish(2);
        assert!(!p.done(4));
    }
    #[test]
    fn threaded_admission_requires_every_ap_and_release_publication() {
        let p = Probe::<4>::new();
        assert!(p.request());
        std::thread::scope(|s| {
            for i in 1..4 {
                let p = &p;
                s.spawn(move || {
                    assert!(p.enter(i));
                    while p.gate() == 0 {
                        std::hint::spin_loop();
                    }
                    assert_eq!(p.gate(), 1);
                    p.finish(i);
                });
            }
            while !p.ready(4) {
                std::hint::spin_loop();
            }
            p.launch();
            while !p.done(4) {
                std::hint::spin_loop();
            }
        });
    }
}
