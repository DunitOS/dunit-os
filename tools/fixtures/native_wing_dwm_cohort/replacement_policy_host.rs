//! Exercises production policy only. These are not kernel Child or browser tests.
#![allow(dead_code)] // integration-only APIs compiled for the actual native supervisor
#[path = "../../../userspace/system_apps/init/src/cohort_graceful_policy.rs"]
mod cohort_graceful_policy;
#[path = "../../../userspace/system_apps/init/src/cohort_policy.rs"]
mod cohort_policy;
#[path = "../../../userspace/system_apps/init/src/cohort_replacement_policy.rs"]
mod cohort_replacement_policy;
use cohort_graceful_policy::Observation::{self, Exited, Live, WaitError};
use cohort_policy as p;
use cohort_replacement_policy::{self as r, Step, Transition};
const IDS: p::Ids = p::Ids {
    web: 101,
    network: 102,
};
const NEXT: p::Ids = p::Ids {
    web: 103,
    network: 102,
};
const ZERO: Observation = Exited { kind: 0, code: 0 };
fn q(op: u16, ids: p::Ids) -> [u8; 40] {
    p::reply(op, Some(ids), 0, 0, 0)
}
fn start() -> Transition {
    Transition::begin(&q(r::REQUEST, NEXT), IDS, 7, 8, 100).unwrap()
}
#[test]
fn exact_start_rejects_bad_envelope_old_identity_and_pid_reuse() {
    for i in [0, 4, 6, 16, 24, 28, 32, 36, 39] {
        let mut b = q(r::REQUEST, NEXT);
        b[i] ^= 1;
        assert!(Transition::begin(&b, IDS, 7, 8, 100).is_err());
    }
    assert!(Transition::begin(&q(r::REQUEST, NEXT)[..39], IDS, 7, 8, 100).is_err());
    for id in [0, 101, 102, u64::MAX - 1, u64::MAX] {
        assert!(Transition::begin(
            &q(
                r::REQUEST,
                p::Ids {
                    web: id,
                    network: 102
                }
            ),
            IDS,
            7,
            8,
            100
        )
        .is_err());
    }
    assert!(Transition::begin(&q(r::REQUEST, NEXT), IDS, 8, 8, 100).is_err());
    let s = start();
    for id in [0, 1, 7, 8, u32::MAX] {
        assert_eq!(s.started(id), Err(p::SPAWN));
    }
    assert_eq!(s.started(9), Ok(p::reply(r::STARTED, Some(NEXT), 9, 8, 0)));
}
#[test]
fn exact_commit_then_real_old_zero_wait_only() {
    let mut s = start();
    let committed = q(r::COMMITTED, NEXT);
    assert_eq!(s.check(101, true, Live, Live, Live, None), Ok(Step::Wait));
    assert_eq!(
        s.check(102, true, ZERO, Live, Live, None),
        Err(p::MEMBER_EXIT)
    );
    assert_eq!(
        s.check(103, true, Live, Live, Live, Some(&committed)),
        Ok(Step::CommitReady)
    );
    assert_eq!(
        s.commit_ready_packet(),
        p::reply(r::COMMIT_READY, Some(NEXT), 7, 8, 0)
    );
    assert_eq!(
        s.check(104, true, ZERO, Live, Live, None),
        Err(p::MEMBER_EXIT)
    ); // no READY send yet
    s.commit_ready_sent();
    assert_eq!(
        s.check(105, true, Live, Live, Live, Some(&committed)),
        Err(p::PROTOCOL)
    );
    assert_eq!(s.check(106, true, Live, Live, Live, None), Ok(Step::Wait));
    assert_eq!(
        s.check(107, true, ZERO, Live, Live, None),
        Ok(Step::CleanOldWait)
    );
    assert_eq!(
        s.old_reaped_packet(),
        p::reply(r::OLD_REAPED, Some(NEXT), 7, 8, 0)
    );
}
#[test]
fn old_fault_or_missing_new_network_owner_never_counts() {
    let mut s = start();
    s.commit_ready_sent();
    for status in [
        Exited { kind: 0, code: 1 },
        Exited { kind: 0, code: -9 },
        Exited { kind: 6, code: -6 },
        WaitError,
    ] {
        assert_eq!(
            s.check(102, true, status, Live, Live, None),
            Err(p::MEMBER_EXIT)
        );
    }
    for status in [ZERO, Exited { kind: 6, code: -6 }, WaitError] {
        assert_eq!(
            s.check(102, true, ZERO, status, Live, None),
            Err(p::MEMBER_EXIT)
        );
        assert_eq!(
            s.check(102, true, ZERO, Live, status, None),
            Err(p::MEMBER_EXIT)
        );
    }
    assert_eq!(
        s.check(102, false, ZERO, Live, Live, None),
        Err(p::PROTOCOL)
    );
}
#[test]
fn wrong_order_and_second_request_never_launch() {
    let s = start();
    for op in [
        r::REQUEST,
        r::STARTED,
        r::OLD_REAPED,
        r::COMMIT_READY,
        p::RETIRE,
        6,
    ] {
        assert!(s
            .check(102, true, Live, Live, Live, Some(&q(op, NEXT)))
            .is_err());
    }
    let commit = q(r::COMMITTED, NEXT);
    for i in [0, 4, 8, 16, 24, 28, 32, 36, 39] {
        let mut b = commit;
        b[i] ^= 1;
        assert!(s.check(103, true, Live, Live, Live, Some(&b)).is_err());
    }
    assert!(s.check(103, true, ZERO, Live, Live, Some(&commit)).is_err());
}
#[test]
fn deadline_never_extended() {
    let mut s = start();
    s.commit_ready_sent();
    assert_eq!(
        s.check(60_099, true, ZERO, Live, Live, None),
        Ok(Step::CleanOldWait)
    );
    assert_eq!(
        s.check(60_100, true, ZERO, Live, Live, None),
        Err(p::TIMEOUT)
    );
    assert!(Transition::begin(&q(r::REQUEST, NEXT), IDS, 7, 8, u64::MAX).is_err());
}
#[test]
fn original_parser_unchanged() {
    for op in [
        r::REQUEST,
        r::STARTED,
        r::COMMITTED,
        r::COMMIT_READY,
        r::OLD_REAPED,
    ] {
        assert!(p::parse_control(&q(op, NEXT)).is_none());
    }
    assert_eq!(
        p::parse_control(&p::reply(p::RETIRE, None, 0, 0, 0)),
        Some(p::Input::Retire)
    );
}
