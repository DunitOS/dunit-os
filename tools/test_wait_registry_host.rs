//! Test exactly the common registration core called by the x86 WaitQueue
//! and the ARM private timer owner. No fake clock or scheduler is claimed.
extern crate alloc;
#[path = "../kernel/src/clock/wait_registry.rs"]
mod wait_registry;
use wait_registry::{deadline_due, Registry, TimedEntry};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Entry(u64, Option<u64>);
impl TimedEntry for Entry {
    fn deadline(&self) -> Option<u64> {
        self.1
    }
}

#[test]
fn empty_notification_wins_admission_race_and_timer_does_not_notify() {
    let mut r = Registry::<Entry>::new();
    let before = r.checkpoint();
    assert_eq!(r.due_cutoff(u64::MAX), None);
    assert!(!r.changed(before));
    let cutoff = r.notify();
    assert!(r.changed(before));
    let after = r.checkpoint();
    let g = r.push(Entry(4, Some(10)));
    assert!(g >= cutoff);
    assert!(r.take_before(cutoff, |_| true).is_none());
    assert!(r.due_cutoff(9).is_none());
    assert!(r.due_cutoff(10).is_some());
    assert!(!r.changed(after));
}

#[test]
fn callback_reregister_cannot_be_selected_by_earlier_pass() {
    let mut r = Registry::new();
    let old = r.push(Entry(1, Some(5)));
    let old2 = r.push(Entry(2, Some(7)));
    let cutoff = r.notify();
    assert_eq!(r.take_before(cutoff, |_| true).unwrap().generation, old);
    let new = r.push(Entry(1, Some(2)));
    assert!(new > old2);
    assert_eq!(r.take_before(cutoff, |_| true).unwrap().generation, old2);
    assert!(r.take_before(cutoff, |_| true).is_none());
    assert_eq!(r.refresh_deadline(), Some(2));
    let cutoff = r.due_cutoff(2).unwrap();
    assert_eq!(
        r.take_before(cutoff, |e| deadline_due(e.deadline(), 2))
            .unwrap()
            .generation,
        new
    );
    assert_eq!(r.refresh_deadline(), None);
}

#[test]
fn cancelled_lower_bound_rechecks_live_entries_and_exact_rearm() {
    let mut r = Registry::new();
    let early = r.push(Entry(8, Some(10)));
    let later = r.push(Entry(8, Some(20)));
    r.push(Entry(3, None));
    r.retain(|entry| entry.generation != early);
    let stale_scan = r.due_cutoff(10).unwrap();
    assert!(r
        .take_before(stale_scan, |e| deadline_due(e.deadline(), 10))
        .is_none());
    assert_eq!(r.refresh_deadline(), Some(20));
    assert!(r.due_cutoff(19).is_none());
    let cutoff = r.due_cutoff(20).unwrap();
    assert_eq!(
        r.take_before(cutoff, |e| deadline_due(e.deadline(), 20))
            .unwrap()
            .generation,
        later
    );
    assert_eq!(r.refresh_deadline(), None);
    assert_eq!(r.len(), 1);
}

#[test]
fn coalesced_expiration_preserves_insertion_fifo_and_indefinite_waits() {
    let mut r = Registry::new();
    let g1 = r.push(Entry(1, Some(40)));
    let _indefinite = r.push(Entry(99, None));
    let g2 = r.push(Entry(2, Some(20)));
    let g3 = r.push(Entry(3, Some(40)));
    let future = r.push(Entry(4, Some(41)));
    let cutoff = r.due_cutoff(40).unwrap();
    for expect in [g1, g2, g3] {
        assert_eq!(
            r.take_before(cutoff, |e| deadline_due(e.deadline(), 40))
                .unwrap()
                .generation,
            expect
        );
    }
    assert!(r
        .take_before(cutoff, |e| deadline_due(e.deadline(), 40))
        .is_none());
    assert_eq!(r.refresh_deadline(), Some(41));
    assert_eq!(
        r.take_before(r.due_cutoff(41).unwrap(), |e| deadline_due(
            e.deadline(),
            41
        ))
        .unwrap()
        .generation,
        future
    );
    assert_eq!(r.refresh_deadline(), None);
}

#[test]
fn bounded_preallocation_rejects_full_without_mutating_identity_or_deadline() {
    let mut r = Registry::new();
    assert!(r.try_push_bounded(Entry(1, Some(1)), 4).is_none());
    r.try_reserve_limit(2).unwrap();
    let a = r.try_push_bounded(Entry(1, Some(2)), 2).unwrap();
    let b = r.try_push_bounded(Entry(2, Some(3)), 2).unwrap();
    assert_eq!(r.refresh_deadline(), Some(2));
    assert!(r.try_push_bounded(Entry(3, Some(0)), 2).is_none());
    assert_eq!(r.refresh_deadline(), Some(2));
    assert_eq!(r.len(), 2);
    r.retain(|entry| entry.generation != a);
    let c = r.try_push_bounded(Entry(4, Some(0)), 2).unwrap();
    assert_eq!(c, b + 1);
    assert_eq!(r.refresh_deadline(), Some(0));
}

#[test]
fn absolute_extremes_not_confused_with_indefinite() {
    assert!(!deadline_due(None, u64::MAX));
    let mut r = Registry::new();
    let never = r.push(Entry(0, None));
    let max = r.push(Entry(1, Some(u64::MAX)));
    assert_eq!(r.refresh_deadline(), Some(u64::MAX));
    assert!(r.due_cutoff(u64::MAX - 1).is_none());
    let cutoff = r.due_cutoff(u64::MAX).unwrap();
    assert_eq!(
        r.take_before(cutoff, |e| deadline_due(e.deadline(), u64::MAX))
            .unwrap()
            .generation,
        max
    );
    assert_eq!(r.refresh_deadline(), None);
    let cutoff = r.notify();
    assert_eq!(r.take_before(cutoff, |_| true).unwrap().generation, never);
}

#[test]
fn deadline_refresh_includes_callback_insertions_and_second_due_pass() {
    let mut r = Registry::new();
    r.push(Entry(1, Some(5)));
    let cutoff = r.due_cutoff(5).unwrap();
    assert!(r
        .take_before(cutoff, |e| deadline_due(e.deadline(), 5))
        .is_some());
    // Simulates the lock being released for an actual scheduler callback.
    let second = r.push(Entry(2, Some(1)));
    assert!(r
        .take_before(cutoff, |e| deadline_due(e.deadline(), 5))
        .is_none());
    assert_eq!(r.refresh_deadline(), Some(1));
    let cutoff = r.due_cutoff(5).unwrap();
    assert_eq!(
        r.take_before(cutoff, |e| deadline_due(e.deadline(), 5))
            .unwrap()
            .generation,
        second
    );
    assert_eq!(r.refresh_deadline(), None);
}
