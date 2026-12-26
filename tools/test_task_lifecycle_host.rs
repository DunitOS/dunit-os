//! Shared state transitions and execution fence. The source-backed x86
//! parking, registry/lease and finalization tests check real lock owners.
#[path = "../kernel/src/execution_admission.rs"]
mod execution_admission;
#[path = "../kernel/src/task_lifecycle.rs"]
mod task_lifecycle;
use task_lifecycle::{ExecutionFence, TaskState as S};

#[test]
fn existing_state_graph_preserves_terminal_and_ready_policy() {
    for s in [S::Prepared, S::Ready, S::Running, S::Blocked] {
        assert_eq!(s.make_ready(), Some(S::Ready));
        assert_eq!(s.close(), Some(S::Dead));
        assert!(s.reap().is_none());
    }
    for s in [S::Dead, S::Reaped] {
        assert!(s.make_ready().is_none());
        assert!(s.start().is_none());
        assert!(s.suspend(true).is_none());
        assert!(s.wake().is_none());
        assert!(s.close().is_none());
    }
    assert_eq!(S::Ready.start(), Some(S::Running));
    assert_eq!(S::Running.suspend(false), Some(S::Ready));
    assert_eq!(S::Running.suspend(true), Some(S::Blocked));
    assert_eq!(S::Blocked.wake(), Some(S::Ready));
    assert_eq!(S::Dead.reap(), Some(S::Reaped));
    assert!(S::Prepared.start().is_none());
    assert!(S::Ready.wake().is_none());
    assert!(S::Blocked.start().is_none());
    assert!(S::Running.start().is_none());
}

#[test]
fn wake_during_active_slice_does_not_grant_another_cpu() {
    let mut fence = ExecutionFence::new();
    let t = fence.reserve(0).unwrap();
    let mut state = S::Ready.start().unwrap();
    assert!(fence.start(t, 0));
    state = state.suspend(true).unwrap(); // actual parked metadata
    assert_eq!(state, S::Blocked);
    state = state.wake().unwrap(); // producer can win before HAL return
    assert_eq!(state, S::Ready);
    assert!(fence.busy() && fence.retirement_blocked());
    assert_eq!(fence.active_cpu(), Some(0));
    assert!(fence.reserve(1).is_none());
    assert!(!fence.release(t));
    fence.returned(t);
    assert!(fence.entered() && fence.active_cpu().is_none());
    assert!(fence.reserve(1).is_none());
    assert!(fence.release(t));
    assert!(!fence.busy());
    let fresh = fence.reserve(1).unwrap();
    assert!(!fence.start(t, 0));
    assert!(!fence.release(t));
    assert!(fence.start(fresh, 1));
    fence.returned(fresh);
    assert!(fence.release(fresh));
}

#[test]
fn real_returned_owner_finalization_keeps_cleanup_fence_after_retire() {
    let mut fence = ExecutionFence::new();
    let t = fence.reserve(2).unwrap();
    let mut state = S::Ready.start().unwrap();
    assert!(fence.start(t, 2));
    assert!(!fence.begin_finalization(None));
    assert!(!fence.begin_finalization(Some(2)));
    fence.returned(t);
    assert!(!fence.begin_finalization(None));
    assert!(!fence.begin_finalization(Some(1)));
    assert!(fence.begin_finalization(Some(2)));
    state = state.close().unwrap();
    assert_eq!(state, S::Dead);
    assert!(fence.busy() && fence.finalizing() && fence.admission_busy());
    assert!(!fence.complete_finalization()); // backing remains pinned
    assert!(!fence.retire_returned(1));
    assert!(fence.retire_returned(2));
    assert!(!fence.admission_busy());
    assert!(fence.busy() && fence.retirement_blocked());
    assert!(fence.reserve(2).is_none()); // ticket released != exit published
    assert!(fence.complete_finalization());
    assert!(!fence.busy() && !fence.retirement_blocked());
    state = state.reap().unwrap();
    assert_eq!(state, S::Reaped);
    assert!(state.start().is_none());
}

#[test]
fn reserved_external_cancel_never_revives_old_generation() {
    let mut fence = ExecutionFence::new();
    let old = fence.reserve(0).unwrap();
    assert!(!fence.entered());
    assert!(fence.begin_finalization(None));
    assert!(!fence.start(old, 0));
    assert!(!fence.release(old));
    assert!(!fence.begin_finalization(None));
    assert!(fence.reserve(0).is_none());
    assert!(fence.complete_finalization());
    assert!(!fence.complete_finalization());
    let new = fence.reserve(0).unwrap();
    assert!(!fence.start(old, 0));
    assert!(fence.start(new, 0));
    fence.returned(new);
    assert!(fence.release(new));
}

#[test]
fn retry_and_fault_reentry_release_only_returned_ticket() {
    let mut fence = ExecutionFence::new();
    let mut state = S::Ready;
    for _ in 0..3 {
        let t = fence.reserve(0).unwrap();
        state = state.start().unwrap();
        assert!(fence.start(t, 0));
        fence.returned(t);
        assert!(fence.reserve(0).is_none());
        state = state.suspend(false).unwrap();
        assert!(fence.release(t));
    }
    let final_ticket = fence.reserve(0).unwrap();
    state = state.start().unwrap();
    assert!(fence.start(final_ticket, 0));
    fence.returned(final_ticket);
    assert!(fence.begin_finalization(Some(0)));
    state = state.close().unwrap();
    assert!(fence.release(final_ticket));
    assert!(fence.busy());
    assert!(fence.complete_finalization());
    assert_eq!(state.reap(), Some(S::Reaped));
}
