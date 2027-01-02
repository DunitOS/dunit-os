extern crate alloc;
#[path="../kernel/src/runnable_queue.rs"] mod runnable_queue;
#[allow(dead_code)] #[path="../kernel/src/arch/mod.rs"] mod arch;
#[no_mangle] extern "C" fn hal_mp_send_reschedule(_:u64)->i32 {
    unreachable!("host queue test does not wake a CPU")
}
use std::sync::atomic::{AtomicU64,Ordering};
#[derive(Clone,Copy,PartialEq,Eq,Debug)] pub struct ProcessId(pub u64);
#[derive(Debug)] pub enum ProcessError {NotRunnable,SchedulerUnavailable}
static READY:AtomicU64=AtomicU64::new(0);
pub fn is_pid_runnable(pid:ProcessId)->bool {READY.load(Ordering::Relaxed)&(1<<pid.0)!=0}
fn runnable_preference(pid:ProcessId)->Option<scheduler::ReadyPreference> {
    is_pid_runnable(pid).then(scheduler::ReadyPreference::default)
}
mod memory {pub fn serial_write(_: &str) {}}
mod cpu {pub fn index()->usize {0}}
mod interrupts {pub fn has_deferred_work()->bool {false}}
mod sync {
    pub fn interrupts_enabled()->bool {true}
    pub fn disable_interrupts() {}
    pub fn enable_interrupts() {}
    pub struct SpinLock<T>(std::sync::Mutex<T>);
    impl<T> SpinLock<T> {
        pub const fn new(value:T)->Self {Self(std::sync::Mutex::new(value))}
        pub fn lock(&self)->std::sync::MutexGuard<'_,T>{self.0.lock().unwrap()}
    }
}
#[path="../kernel/src/process/scheduler.rs"] mod scheduler;
#[test]
fn excluding_a_ready_thread_does_not_lose_it_when_its_parent_blocks() {
    scheduler::init();
    READY.store(1<<2,Ordering::Relaxed);
    scheduler::enqueue_ready(ProcessId(2)).unwrap();
    assert_eq!(scheduler::pick_next_candidate_excluding(ProcessId(2)),None);
    assert_eq!(scheduler::ready_len(),1);
    assert!(scheduler::has_ready_tasks());
    assert_eq!(scheduler::pick_next_candidate(),Some(ProcessId(2)));
    READY.store((1<<1)|(1<<2),Ordering::Relaxed);
    scheduler::enqueue_ready(ProcessId(1)).unwrap();
    assert_eq!(scheduler::pick_next_candidate_excluding(ProcessId(2)),Some(ProcessId(1)));
    scheduler::remove(ProcessId(1));
    READY.store(0,Ordering::Relaxed);
    assert!(!scheduler::has_ready_tasks());
    assert_eq!(scheduler::pick_next_candidate(),None);
    assert_eq!(scheduler::ready_len(),0);
    scheduler::init();
    READY.store(1<<2,Ordering::Relaxed);
    assert!(matches!(scheduler::enqueue_installed_pair(ProcessId(2),ProcessId(3)),Err(ProcessError::NotRunnable)));
    assert_eq!(scheduler::ready_len(),0); // parent must not be half-published
    READY.store((1<<2)|(1<<3),Ordering::Relaxed);
    scheduler::enqueue_installed_pair(ProcessId(2),ProcessId(3)).unwrap();
    assert_eq!(scheduler::ready_len(),2);
    assert_eq!(scheduler::pick_next_candidate_excluding(ProcessId(2)),Some(ProcessId(3)));
    assert_eq!(scheduler::pick_next_candidate_excluding(ProcessId(3)),Some(ProcessId(2)));
}
