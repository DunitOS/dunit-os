//! Exercise exact private registry, task ownership, resource destruction
//! and lifecycle metadata without substituting a fake hardware entry.
//! Actual ERET/IRQ/ELF behavior is independently qualified in QEMU.
#[path = "../kernel/src/execution_admission.rs"]
mod execution_admission;
#[path = "../kernel/src/native_wait_status.rs"]
mod native_wait_status;
#[path = "../kernel/src/arch/aarch64/private_lifecycle.rs"]
mod private_lifecycle;
#[path = "../kernel/src/task_identity.rs"]
mod task_identity;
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
use private_lifecycle::{PrivateExecution, SwitchScope, SwitchSession};
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};
use task_identity::TaskIdentity;
static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

struct Backing(Arc<AtomicUsize>);
impl Drop for Backing {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}
fn add(scope: &mut SwitchScope<'_, Backing>, count: &Arc<AtomicUsize>) -> TaskIdentity {
    let id = scope.prepare(Backing(count.clone())).unwrap();
    assert!(!scope.ready(id) && scope.entry_owner(id).is_none());
    scope.publish_prepared(id).unwrap();
    id
}
fn return_slice(scope: &mut SwitchScope<'_, Backing>, id: TaskIdentity) {
    let (task, _actual_resource) = scope.entry_owner(id).unwrap();
    let ticket = task.reserve_slice().unwrap();
    task.start_slice(ticket);
    task.returned_slice(ticket);
}

#[test]
fn returned_task_blocks_other_selection_until_real_publication_boundary() {
    let _serial = SERIAL.lock().unwrap();
    let count = Arc::new(AtomicUsize::new(0));
    let mut session = SwitchSession::<Backing>::acquire().unwrap();
    assert!(SwitchSession::<Backing>::acquire().is_none());
    assert!(PrivateExecution::acquire().is_none());
    let mut scope = session.scope();
    let a = add(&mut scope, &count);
    let b = add(&mut scope, &count);
    assert_ne!(a, b);
    assert!(scope.ready(a) && scope.ready(b));
    assert!(scope.returned_identity().is_none());
    return_slice(&mut scope, a);
    assert_eq!(scope.returned_identity(), Some(a));
    assert!(!scope.ready(a) && !scope.ready(b));
    assert!(scope.entry_owner(b).is_none());
    assert!(scope.returned_resources_mut(a).is_some());
    assert!(scope.returned_resources_mut(b).is_none());
    assert!(scope.resources(a).is_none() && scope.resources(b).is_none());
    assert!(scope.publish_ready(b).is_none());
    scope.publish_ready(a).unwrap();
    assert!(scope.returned_identity().is_none());
    return_slice(&mut scope, b);
    assert_eq!(scope.returned_identity(), Some(b));
    scope.publish_ready(b).unwrap();
    assert!(scope.ready(a) && scope.ready(b));
    assert!(!scope.retired());
    drop(scope);
    assert_eq!(count.load(Ordering::SeqCst), 0);
    drop(session);
    assert_eq!(count.load(Ordering::SeqCst), 2);
    assert!(PrivateExecution::acquire().is_some());
}

#[test]
fn terminal_cleanup_fence_owns_backing_and_result_consumes_once() {
    let _serial = SERIAL.lock().unwrap();
    let count = Arc::new(AtomicUsize::new(0));
    let mut session = SwitchSession::<Backing>::acquire().unwrap();
    let mut scope = session.scope();
    let a = add(&mut scope, &count);
    let b = add(&mut scope, &count);
    return_slice(&mut scope, a);
    assert_eq!(scope.returned_identity(), Some(a));
    assert!(scope.retiring_resources_mut(a).is_none());
    assert!(scope.close_selected(b, 9).is_none());
    scope.close_selected(a, 51).unwrap();
    assert!(scope.returned_identity().is_none());
    assert!(scope.retiring_resources_mut(b).is_none());
    assert!(scope.retiring_resources_mut(a).is_some());
    assert!(!scope.ready(b));
    assert!(scope.entry_owner(b).is_none());
    assert!(scope.finish_retirement(b).is_none());
    assert!(scope.publish_ready(a).is_none());
    assert!(scope.exit_snapshot(a).is_none() && scope.consume_exit(a).is_none());
    assert_eq!(count.load(Ordering::SeqCst), 0);
    let report = scope.finish_retirement(a).unwrap();
    assert_eq!(
        (
            report.id,
            report.code,
            report.lifecycle.returns,
            report.lifecycle.resumes
        ),
        (a, 51, 1, 0)
    );
    assert_eq!(count.load(Ordering::SeqCst), 1); // real destructor before result
    assert!(scope.retiring_resources_mut(a).is_none());
    assert_eq!(scope.exit_snapshot(a), Some(report));
    assert_eq!(scope.exit_snapshot(a), Some(report));
    assert_eq!(scope.consume_exit(a), Some(report));
    assert!(scope.consume_exit(a).is_none());
    assert!(!scope.ready(a) && scope.ready(b));
    assert!(scope.entry_owner(a).is_none());
    // Reuse the now-empty registry storage with a fresh kernel identity.
    let c = add(&mut scope, &count);
    assert_ne!(a, c);
    assert!(c.raw() > a.raw());
    assert!(scope.exit_snapshot(a).is_none() && scope.wake(a, 0).is_none());
    assert!(scope.resources(a).is_none());
    for id in [b, c] {
        return_slice(&mut scope, id);
        scope.publish_ready(id).unwrap();
        return_slice(&mut scope, id);
        scope.close_selected(id, 52).unwrap();
        let r = scope.finish_retirement(id).unwrap();
        assert_eq!((r.lifecycle.returns, r.lifecycle.resumes), (2, 1));
        assert_eq!(scope.consume_exit(id), Some(r));
    }
    assert!(scope.retired());
    assert_eq!(count.load(Ordering::SeqCst), 3);
    drop(scope);
    assert!(PrivateExecution::acquire().is_none());
    drop(session);
    assert!(PrivateExecution::acquire().is_some());
}

#[test]
fn failed_selection_and_scope_drop_do_not_release_cpu_gate_early() {
    let _serial = SERIAL.lock().unwrap();
    let count = Arc::new(AtomicUsize::new(0));
    let mut session = SwitchSession::<Backing>::acquire().unwrap();
    let mut scope = session.scope();
    let a = add(&mut scope, &count);
    let b = add(&mut scope, &count);
    assert!(scope.prepare(Backing(count.clone())).is_none()); // bounded, failed backing moved/dropped
    assert_eq!(count.load(Ordering::SeqCst), 1);
    let _owner = scope.entry_owner(a).unwrap(); // failed validation before real HAL
    assert!(scope.entry_owner(b).is_none());
    drop(scope);
    assert_eq!(count.load(Ordering::SeqCst), 1);
    assert!(SwitchSession::<Backing>::acquire().is_none());
    drop(session);
    assert_eq!(count.load(Ordering::SeqCst), 3);
    assert!(SwitchSession::<Backing>::acquire().is_some());
}

#[test]
fn compatibility_standalone_owner_excludes_a_switch_session() {
    let _serial = SERIAL.lock().unwrap();
    let mut owner = PrivateExecution::acquire().unwrap();
    assert!(SwitchSession::<Backing>::acquire().is_none());
    let mut scope = owner.scope();
    let task = scope.owner();
    let ticket = task.reserve_slice().unwrap();
    task.start_slice(ticket);
    task.returned_slice(ticket);
    drop(scope);
    let r = owner.finish_cleanup().unwrap();
    assert_eq!((r.returns, r.resumes), (1, 0));
    assert!(SwitchSession::<Backing>::acquire().is_none());
    drop(owner);
    assert!(SwitchSession::<Backing>::acquire().is_some());
}

#[test]
fn blocked_owner_requires_exact_consumed_generation_and_cannot_reenter() {
    let _serial = SERIAL.lock().unwrap();
    let count = Arc::new(AtomicUsize::new(0));
    let mut session = SwitchSession::<Backing>::acquire().unwrap();
    let mut scope = session.scope();
    let a = add(&mut scope, &count);
    let b = add(&mut scope, &count);
    return_slice(&mut scope, a);
    assert!(scope.publish_blocked(b, 0).is_none());
    scope.publish_blocked(a, 0).unwrap();
    assert!(scope.blocked(a, 0));
    assert!(!scope.ready(a) && scope.entry_owner(a).is_none());
    assert!(scope.blocked_resources_mut(a, 1).is_none());
    assert!(scope.wake(a, 1).is_none());
    return_slice(&mut scope, b);
    assert!(scope.wake(a, 0).is_none());
    assert!(scope.blocked_resources_mut(a, 0).is_none());
    assert!(scope.publish_blocked(b, 0).is_none());
    scope.publish_blocked(b, 1).unwrap();
    assert!(scope.blocked(a, 0) && scope.blocked(b, 1));
    assert!(scope.entry_owner(a).is_none() && scope.entry_owner(b).is_none());
    assert!(scope.blocked_resources_mut(a, 0).is_some());
    scope.wake(a, 0).unwrap();
    assert!(scope.wake(a, 0).is_none());
    return_slice(&mut scope, a);
    scope.publish_blocked(a, 2).unwrap();
    assert!(scope.wake(a, 0).is_none() && scope.blocked(a, 2));
    scope.wake(b, 1).unwrap();
    assert!(!scope.ready(a) && scope.ready(b));
    drop(scope);
    assert!(SwitchSession::<Backing>::acquire().is_none());
    drop(session);
    assert_eq!(count.load(Ordering::SeqCst), 2);
    let mut next = SwitchSession::<Backing>::acquire().unwrap();
    let mut newer = next.scope();
    let c = add(&mut newer, &count);
    assert!(c.raw() > a.raw() && c.raw() > b.raw());
    assert!(newer.entry_owner(a).is_none() && newer.entry_owner(b).is_none());
    assert!(newer.wake(a, 2).is_none());
}

#[test]
fn actual_parent_authority_holds_child_result_until_exact_consumption() {
    use native_wait_status::ChildWaitError;
    let _serial = SERIAL.lock().unwrap();
    let count = Arc::new(AtomicUsize::new(0));
    let mut session = SwitchSession::<Backing>::acquire().unwrap();
    let mut scope = session.scope();
    let parent = add(&mut scope, &count);
    let child = scope.prepare_child(parent, Backing(count.clone())).unwrap();
    scope.publish_prepared(child).unwrap();
    assert_eq!(
        scope.child_exit_for_current(0),
        Err(ChildWaitError::NoChild)
    ); // no current returned task
    return_slice(&mut scope, parent);
    assert_eq!(
        scope.child_exit_for_current(0),
        Err(ChildWaitError::NotReady)
    );
    assert_eq!(
        scope.child_exit_for_current(child.raw() as u32),
        Err(ChildWaitError::NotReady)
    );
    assert_eq!(
        scope.child_exit_for_current(parent.raw() as u32),
        Err(ChildWaitError::NoChild)
    );
    assert!(scope.close_selected(parent, 1).is_none()); // no fabricated reparent/orphan policy
    scope.publish_ready(parent).unwrap();

    return_slice(&mut scope, child);
    assert_eq!(
        scope.child_exit_for_current(0),
        Err(ChildWaitError::NoChild)
    );
    assert_eq!(
        scope.child_exit_for_current(parent.raw() as u32),
        Err(ChildWaitError::NoChild)
    );
    scope.close_selected(child, 37).unwrap();
    assert!(scope.exit_snapshot(child).is_none());
    assert!(scope.consume_exit(child).is_none());
    assert_eq!(count.load(Ordering::SeqCst), 0);
    let exit = scope.finish_retirement(child).unwrap();
    assert_eq!(count.load(Ordering::SeqCst), 1);
    assert_eq!((exit.id, exit.code), (child, 37));
    assert!(scope.consume_exit(child).is_none()); // trusted generic reaper cannot steal child result
    assert!(scope.consume_child_exit_for_current(exit).is_none()); // no selected parent

    return_slice(&mut scope, parent);
    assert_eq!(scope.child_exit_for_current(0), Ok(exit));
    assert_eq!(scope.child_exit_for_current(child.raw() as u32), Ok(exit));
    assert_eq!(scope.child_exit_for_current(0), Ok(exit)); // observation is non-consuming
    let mut wrong = exit;
    wrong.code = 0;
    assert!(scope.consume_child_exit_for_current(wrong).is_none());
    assert_eq!(scope.child_exit_for_current(0), Ok(exit));
    assert_eq!(scope.consume_child_exit_for_current(exit), Some(exit));
    assert_eq!(
        scope.child_exit_for_current(0),
        Err(ChildWaitError::NoChild)
    );
    assert_eq!(
        scope.child_exit_for_current(child.raw() as u32),
        Err(ChildWaitError::NoChild)
    );
    assert!(scope.consume_child_exit_for_current(exit).is_none());
    scope.close_selected(parent, 0).unwrap();
    let result = scope.finish_retirement(parent).unwrap();
    assert_eq!(scope.consume_exit(parent), Some(result));
    assert!(scope.retired());
    assert_eq!(count.load(Ordering::SeqCst), 2);
}
