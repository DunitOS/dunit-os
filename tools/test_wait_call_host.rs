//! Pure ownership invariants for the production call-scoped wait slot.
use std::cell::Cell;
#[allow(dead_code)]
#[path = "../kernel/src/native_call.rs"] mod native_call;

#[path = "../kernel/src/process/wait_call.rs"]
mod wait_call;
use wait_call::{RestartSite, WaitCallSlot, WaitInvocation, WaitSyscallFrame};

fn site(pc: u64) -> RestartSite {
    RestartSite::new(pc, 0x8000, [0x6000, 1, 0x7000, 1, 40, 0])
}

#[test]
fn normal_resume_and_repark_keep_one_invocation_and_snapshot() {
    let mut slot = WaitCallSlot::new();
    let mut call = Some(WaitInvocation::new((4700, 29)));
    assert!(slot.park(site(0x1000), &mut call));
    assert!(call.is_none());
    let saved = slot.for_context(site(0x1000)).unwrap();
    let mut call = slot.take_matching(saved.id(), site(0x1000));
    assert_eq!(call.as_ref().unwrap().payload(), &(4700, 29));
    assert!(!slot.is_some());

    assert!(slot.park(site(0x1000), &mut call));
    assert_eq!(slot.for_context(site(0x1000)), Some(saved));
    assert_eq!(slot.take_matching(saved.id(), site(0x1000)).unwrap().payload(), &(4700, 29));
    assert!(slot.take_matching(saved.id(), site(0x1000)).is_none());
}

#[test]
fn a_new_invocation_never_matches_an_older_id_or_a_different_context() {
    let mut slot = WaitCallSlot::new();
    let mut call = Some(WaitInvocation::new(1));
    assert!(slot.park(site(0x1000), &mut call));
    let old = slot.for_context(site(0x1000)).unwrap();
    assert_eq!(slot.take_matching(old.id(), site(0x1000)).unwrap().payload(), &1);

    let mut call = Some(WaitInvocation::new(2));
    assert!(slot.park(site(0x1000), &mut call));
    let current = slot.for_context(site(0x1000)).unwrap();
    assert_ne!(old.id(), current.id());
    assert!(slot.abandon(old.id()).is_none());
    assert!(slot.take_matching(old.id(), site(0x1000)).is_none());
    assert!(slot.take_matching(current.id(), site(0x2000)).is_none());
    assert_eq!(slot.for_context(site(0x1000)), Some(current));
    assert_eq!(slot.take_matching(current.id(), site(0x1000)).unwrap().payload(), &2);
}

#[test]
fn detaching_or_rejecting_moves_ownership_without_running_the_destructor() {
    struct Owned<'a>(&'a Cell<usize>);
    impl Drop for Owned<'_> {
        fn drop(&mut self) { self.0.set(self.0.get() + 1); }
    }

    let drops = Cell::new(0);
    let mut slot = WaitCallSlot::new();
    let mut first = Some(WaitInvocation::new(Owned(&drops)));
    let mut other = Some(WaitInvocation::new(Owned(&drops)));
    assert!(slot.park(site(0x1000), &mut first));
    assert!(!slot.park(site(0x2000), &mut other));
    assert!(other.is_some());
    let id = slot.for_context(site(0x1000)).unwrap().id();
    let retired = slot.take_matching(id, site(0x1000));
    assert!(retired.is_some());
    assert_eq!(drops.get(), 0);
    assert!(slot.take().is_none());
    drop(retired);
    drop(other);
    assert_eq!(drops.get(), 2);
}

const WAIT89: u64 = 89;
const EINTR: u64 = (-4i64) as u64;

fn wait_frame() -> WaitSyscallFrame {
    WaitSyscallFrame {
        rax: WAIT89, rip: 0x1000, rcx: 0x1002, rsp: 0x8000,
        args: [0x6000, 1, 0x7000, 1, 40, 0],
    }
}

#[test]
fn matching_async_interrupt_hands_back_post_syscall_eintr() {
    let mut frame = wait_frame();
    let mut slot = WaitCallSlot::new();
    let mut call = Some(WaitInvocation::new((4700, 29)));
    let site = frame.restart_site(WAIT89).unwrap();
    assert!(slot.park(site, &mut call));
    let resume = slot.for_context(site).unwrap();

    let retired = frame.interrupt(&mut slot, resume, WAIT89, EINTR).unwrap();
    assert_eq!(retired.payload(), &(4700, 29));
    assert_eq!(frame, WaitSyscallFrame { rip: 0x1002, rax: EINTR, ..wait_frame() });
    assert!(!slot.is_some());
}

#[test]
fn completed_and_other_frames_do_not_change_or_consume_the_wait() {
    let saved = wait_frame();
    let site = saved.restart_site(WAIT89).unwrap();
    let mut slot = WaitCallSlot::new();
    let mut call = Some(WaitInvocation::new(()));
    assert!(slot.park(site, &mut call));
    let resume = slot.for_context(site).unwrap();

    for unchanged in [
        WaitSyscallFrame { rip: saved.rcx, rax: 1, ..saved },
        WaitSyscallFrame { rip: saved.rcx, ..saved },
        WaitSyscallFrame { rax: 114, ..saved },
        WaitSyscallFrame { rsp: saved.rsp + 8, ..saved },
    ] {
        let mut current = unchanged;
        assert!(current.interrupt(&mut slot, resume, WAIT89, EINTR).is_none());
        assert_eq!(current, unchanged);
        assert_eq!(slot.for_context(site), Some(resume));
    }
}
