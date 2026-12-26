//! Test exact private CPU/session ownership metadata with privileged hardware
//! entry replaced by explicit state calls. Native switching is checked by
//! separate real QEMU ELF/IRQ proof, not by this host harness.
#[path = "../kernel/src/execution_admission.rs"]
mod execution_admission;
#[path = "../kernel/src/arch/aarch64/private_lifecycle.rs"]
mod private_lifecycle;
#[path = "../kernel/src/task_lifecycle.rs"]
mod task_lifecycle;

mod arch {
    pub mod local_irq {
        pub fn enabled() -> bool {
            false
        }
    }
}
mod bootstrap {
    pub mod heap_runtime {
        pub fn cpu_index() -> usize {
            0
        }
    }
}

use private_lifecycle::{PrivateExecution, SwitchSession};
static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn returned_task_blocks_other_selection_until_real_publication_boundary() {
    let _serial = SERIAL.lock().unwrap();
    let mut session = SwitchSession::acquire().unwrap();
    assert!(SwitchSession::acquire().is_none());
    assert!(PrivateExecution::acquire().is_none());
    let mut scope = session.scope();
    assert!(scope.entry_owner(2).is_none());
    assert!(scope.ready(0) && scope.ready(1));
    let task = scope.entry_owner(0).unwrap();
    let ticket = task.reserve_slice().unwrap();
    task.start_slice(ticket);
    task.returned_slice(ticket);
    assert!(!scope.ready(0) && !scope.ready(1));
    assert!(scope.entry_owner(1).is_none());
    assert!(scope.publish_ready(1).is_none()); // wrong owner
    scope.publish_ready(0).unwrap();
    assert!(scope.ready(0) && scope.ready(1));
    let task = scope.entry_owner(1).unwrap();
    let ticket = task.reserve_slice().unwrap();
    task.start_slice(ticket);
    task.returned_slice(ticket);
    scope.publish_ready(1).unwrap();
    assert!(scope.ready(0) && scope.ready(1));
    assert!(!scope.retired());
    drop(scope);
    drop(session);
    assert!(PrivateExecution::acquire().is_some());
}

#[test]
fn terminal_cleanup_fence_blocks_other_task_then_retires_both() {
    let _serial = SERIAL.lock().unwrap();
    let mut session = SwitchSession::acquire().unwrap();
    let mut scope = session.scope();
    let task = scope.entry_owner(0).unwrap();
    let ticket = task.reserve_slice().unwrap();
    task.start_slice(ticket);
    task.returned_slice(ticket);
    assert!(scope.close_selected(1).is_none());
    scope.close_selected(0).unwrap();
    assert!(!scope.ready(1));
    assert!(scope.entry_owner(1).is_none()); // actual backing still fenced
    assert!(scope.finish_retirement(1).is_none());
    assert!(scope.publish_ready(0).is_none());
    let report = scope.finish_retirement(0).unwrap();
    assert_eq!((report.returns, report.resumes), (1, 0));
    assert!(!scope.ready(0));
    assert!(scope.ready(1));
    assert!(scope.entry_owner(0).is_none());
    let task = scope.entry_owner(1).unwrap();
    let ticket = task.reserve_slice().unwrap();
    task.start_slice(ticket);
    task.returned_slice(ticket);
    scope.publish_ready(1).unwrap();
    let task = scope.entry_owner(1).unwrap();
    let next = task.reserve_slice().unwrap();
    assert_ne!(ticket, next); // same owner never aliases previous ticket
    task.start_slice(next);
    task.returned_slice(next);
    scope.close_selected(1).unwrap();
    let report = scope.finish_retirement(1).unwrap();
    assert_eq!((report.returns, report.resumes), (2, 1));
    assert!(scope.retired());
    drop(scope);
    assert!(PrivateExecution::acquire().is_none()); // session gate still held
    drop(session);
    assert!(PrivateExecution::acquire().is_some());
}

#[test]
fn failed_selection_and_scope_drop_do_not_release_cpu_gate_early() {
    let _serial = SERIAL.lock().unwrap();
    let mut session = SwitchSession::acquire().unwrap();
    let mut scope = session.scope();
    // Model a failed validation before entering hardware; both task owners
    // are still safely closable and the session retains its CPU gate.
    let _owner = scope.entry_owner(0).unwrap();
    drop(scope);
    assert!(SwitchSession::acquire().is_none());
    drop(session);
    assert!(SwitchSession::acquire().is_some());
}

#[test]
fn compatibility_standalone_owner_excludes_a_switch_session() {
    let _serial = SERIAL.lock().unwrap();
    let mut owner = PrivateExecution::acquire().unwrap();
    assert!(SwitchSession::acquire().is_none());
    let mut scope = owner.scope();
    let task = scope.owner();
    let ticket = task.reserve_slice().unwrap();
    task.start_slice(ticket);
    task.returned_slice(ticket);
    drop(scope);
    let result = owner.finish_cleanup().unwrap();
    assert_eq!((result.returns, result.resumes), (1, 0));
    assert!(SwitchSession::acquire().is_none());
    drop(owner);
    assert!(SwitchSession::acquire().is_some());
}
