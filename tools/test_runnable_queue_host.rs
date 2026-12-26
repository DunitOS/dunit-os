//! Exact common queue storage. No synthetic task execution or performance
//! claims: scheduler lock/reentrant checks are in test_scheduler_queue.py.
extern crate alloc;
#[path = "../kernel/src/runnable_queue.rs"]
mod runnable_queue;
use runnable_queue::{ReadyPreference, RunnableQueue};

fn pref(last_cpu: Option<usize>, woken: bool) -> ReadyPreference {
    ReadyPreference { last_cpu, woken }
}

#[test]
fn round_robin_and_remove_adjust_cursor() {
    let mut q = RunnableQueue::new();
    for id in 0..4 {
        q.enqueue(id, pref(None, false));
    }
    for id in [0, 1, 2, 3, 0] {
        assert_eq!(q.next_candidate(0, None).unwrap().id, id);
    }
    let one = q.next_candidate(0, None).unwrap();
    assert_eq!(one.id, 1);
    assert!(q.remove_candidate(one));
    assert_eq!(q.next_candidate(0, None).unwrap().id, 2);
    q.remove(3);
    assert_eq!(q.next_candidate(0, None).unwrap().id, 0);
    q.remove(0);
    q.remove(2);
    assert!(q.next_candidate(0, None).is_none());
}

#[test]
fn exact_generation_refresh_and_aba() {
    let mut q = RunnableQueue::new();
    q.enqueue(7, pref(None, false));
    let stale = q.next_candidate(0, None).unwrap();
    q.enqueue(7, pref(Some(0), true));
    let fresh = q.candidate_at(0).unwrap();
    assert_ne!(stale, fresh);
    assert!(!q.contains(stale));
    assert!(!q.remove_candidate(stale));
    assert!(q.contains(fresh));
    q.remove(7);
    q.enqueue(7, pref(None, false));
    assert!(!q.contains(fresh));
    assert!(!q.remove_candidate(fresh));
    assert_eq!(q.len(), 1);
}

#[test]
fn bounded_preallocation_rejects_growth_without_identity_or_cursor_change() {
    let mut q = RunnableQueue::new();
    assert!(q.try_enqueue_bounded(1, pref(None, false), 2).is_none());
    q.try_reserve_limit(2).unwrap();
    let a = q.try_enqueue_bounded(1, pref(None, false), 2).unwrap();
    let b = q.try_enqueue_bounded(2, pref(None, false), 2).unwrap();
    let snapshot = q.snapshot();
    assert!(q.try_enqueue_bounded(3, pref(Some(0), true), 2).is_none());
    assert!(q.try_enqueue_bounded(1, pref(None, false), 1).is_none());
    assert_eq!(q.snapshot(), snapshot);
    let this = q.try_enqueue_bounded(1, pref(None, false), 2).unwrap();
    assert!(!q.contains(a));
    assert!(q.contains(this));
    assert!(q.contains(b));
    assert!(q.remove_candidate(b));
    assert!(q.try_enqueue_bounded(3, pref(None, false), 2).is_some());
    assert_eq!(q.len(), 2);
}

#[test]
fn wake_precedes_locality_and_refresh_does_not_remove_deferral_protection() {
    let mut q = RunnableQueue::new();
    q.enqueue(1, pref(None, false));
    q.enqueue(2, pref(Some(0), false));
    q.enqueue(3, pref(None, true));
    q.enqueue(4, pref(None, false));
    let initial = q.snapshot();
    let wake = q.next_candidate(0, None).unwrap();
    assert_eq!(wake.id, 3);
    // Lookahead reordered the queue. An idle snapshot must be invalidated.
    assert_ne!(q.snapshot(), initial);
    assert!(q.remove_candidate(wake));
    let local = q.next_candidate(0, None).unwrap();
    assert_eq!(local.id, 2);
    assert!(q.remove_candidate(local));
    q.enqueue(1, pref(None, false));
    q.enqueue(4, pref(Some(0), true));
    assert_eq!(q.next_candidate(0, None).unwrap().id, 1);
}

#[test]
fn lookahead_four_does_not_skip_to_distant_boost() {
    let mut q = RunnableQueue::new();
    for id in 0..6 {
        q.enqueue(id, pref(None, id == 4));
    }
    let before = q.snapshot();
    assert_eq!(q.next_candidate(0, None).unwrap().id, 0);
    assert_eq!(q.snapshot(), before); // mere traversal changes no readiness generation
    let boosted = q.next_candidate(0, None).unwrap();
    assert_eq!(boosted.id, 4);
}

#[test]
fn excluded_candidate_is_not_discarded_or_boosted() {
    let mut q = RunnableQueue::new();
    q.enqueue(1, pref(None, false));
    q.enqueue(2, pref(Some(0), true));
    q.enqueue(3, pref(None, false));
    assert_eq!(q.next_candidate(0, Some(2)).unwrap().id, 1);
    // The existing caller filters a head exclusion outside the lock. The
    // storage must preserve that candidate for a subsequent ordinary pick.
    let excluded = q.next_candidate(0, Some(2)).unwrap();
    assert_eq!(excluded.id, 2);
    assert!(q.contains(excluded));
    assert_eq!(q.next_candidate(0, Some(2)).unwrap().id, 3);
    assert_eq!(q.len(), 3);
}
