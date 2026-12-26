//! Shared actual native status encoding and existing ready/missing/pending
//! behavior. Authority and resource ownership are tested separately.
#[path = "../kernel/src/native_wait_status.rs"]
mod native_wait_status;
use native_wait_status::{select_ready, ChildWaitError, WaitStatus};

#[test]
fn exact_native_wait_wire_signed_values() {
    assert_eq!(WaitStatus::SIZE, 8);
    assert_eq!(core::mem::size_of::<WaitStatus>(), 8);
    assert_eq!(
        WaitStatus { kind: 0, code: 37 }.bytes(),
        [0, 0, 0, 0, 37, 0, 0, 0]
    );
    assert_eq!(
        WaitStatus { kind: -2, code: 0 }.bytes(),
        [254, 255, 255, 255, 0, 0, 0, 0]
    );
    assert_eq!(
        WaitStatus { kind: 1, code: -14 }.bytes(),
        [1, 0, 0, 0, 242, 255, 255, 255]
    );
}

#[test]
fn ready_child_not_blocked_by_first_live_matching_sibling() {
    assert_eq!(select_ready([(11, false), (12, true), (13, true)]), Ok(12));
    assert_eq!(
        select_ready([(11, false), (12, false)]),
        Err(ChildWaitError::NotReady)
    );
    assert_eq!(select_ready::<u64>([]), Err(ChildWaitError::NoChild));
    let mut observations = 0;
    let first = select_ready((1..100).map(|key| {
        observations += 1;
        (key, key == 2)
    }));
    assert_eq!(first, Ok(2));
    assert_eq!(observations, 2);
}
