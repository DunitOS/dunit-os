// Actual pure private policy modules, no host process/network stand-in.
#[path = "../../../userspace/system_apps/init/src/cohort_policy.rs"]
mod cohort_policy;
#[path = "../../../userspace/system_apps/init/src/cohort_graceful_policy.rs"]
mod cohort_graceful_policy;
use cohort_policy as p;
use cohort_graceful_policy as g;
use g::{Decision, GracefulRetirement, Observation};
const IDS:p::Ids=p::Ids{web:101,network:102};
const WEB:u32=17;
const NET:u32=18;
const NOW:u64=100;
const CLEAN:Observation=Observation::Exited{kind:0,code:0};
fn request()->[u8;p::FRAME_LEN]{p::reply(g::GRACEFUL_RETIRE,Some(IDS),0,0,0)}
fn start()->GracefulRetirement{GracefulRetirement::begin(&request(),IDS,WEB,NET,true,true,true,NOW).unwrap()}
#[test] fn exact_private_request_and_echo(){
    assert_eq!(p::FAILED,5);assert_eq!(p::SCOPE_TCP_DNS,2);
    let q=request();assert!(g::is_graceful_request(&q));let s=start();
    assert_eq!(s.ready_packet(),p::reply(g::GRACEFUL_READY,Some(IDS),WEB,NET,0));
    assert_eq!(s.retired_packet(),p::reply(p::RETIRED,Some(IDS),0,0,0));
    for i in [0,4,8,16,24,28,32,36,39]{let mut b=q;b[i]^=1;assert!(GracefulRetirement::begin(&b,IDS,WEB,NET,true,true,true,NOW).is_err());}
    assert!(GracefulRetirement::begin(&q[..39],IDS,WEB,NET,true,true,true,NOW).is_err());
}
#[test] fn only_running_selected_owner_and_actual_live_children(){
    for (running,owner,live) in [(false,true,true),(true,false,true),(true,true,false)]{
      assert!(GracefulRetirement::begin(&request(),IDS,WEB,NET,running,owner,live,NOW).is_err());
    }
    for (web,net) in [(0,NET),(1,NET),(WEB,WEB),(u32::MAX,NET),(WEB,u32::MAX)]{
      assert!(GracefulRetirement::begin(&request(),IDS,web,net,true,true,true,NOW).is_err());
    }
    for ids in [p::Ids{web:0,network:102},p::Ids{web:101,network:101},p::Ids{web:u64::MAX-1,network:102}]{
      assert!(GracefulRetirement::begin(&p::reply(g::GRACEFUL_RETIRE,Some(ids),0,0,0),ids,WEB,NET,true,true,true,NOW).is_err());
    }
}
#[test] fn old_direct_parser_rejects_both_new_private_opcodes(){
    let mut old=p::Policy::new();assert!(p::parse_control(&request()).is_none());
    assert_eq!(old.control(&request()),p::Action::Retire(p::PROTOCOL));
    assert!(p::parse_control(&start().ready_packet()).is_none());
    let mut old_cancel=p::Policy::new();assert_eq!(old_cancel.control(&p::reply(p::RETIRE,None,0,0,0)),p::Action::Retire(0));
}
#[test] fn both_actual_wait_zero_only_order_independent(){
    let s=start();assert_eq!(s.check(NOW,true,true,Observation::Live,Observation::Live),Decision::Wait);
    assert_eq!(s.check(NOW,true,true,CLEAN,Observation::Live),Decision::Wait);
    assert_eq!(s.check(NOW,true,true,Observation::Live,CLEAN),Decision::Wait);
    assert_eq!(s.check(NOW+1,true,true,CLEAN,CLEAN),Decision::ReportClean);
}
#[test] fn actual_failure_prepared_fault_or_wait_error_never_clean(){
    let s=start();for failed in [Observation::Exited{kind:0,code:1},Observation::Exited{kind:0,code:-9},Observation::Exited{kind:6,code:-6},Observation::Exited{kind:-2,code:0},Observation::WaitError]{
      assert_eq!(s.check(NOW,true,true,failed,CLEAN),Decision::Abort(p::MEMBER_EXIT));
      assert_eq!(s.check(NOW,true,true,CLEAN,failed),Decision::Abort(p::MEMBER_EXIT));
    }
}
#[test] fn unexpected_control_and_owner_eof_failure_sticky_even_both_zero(){
    let s=start();assert_eq!(s.check(NOW,false,true,CLEAN,CLEAN),Decision::Abort(p::PROTOCOL));
    assert_eq!(s.check(NOW,true,false,CLEAN,CLEAN),Decision::Abort(p::PROTOCOL));
    assert_eq!(s.check(NOW,true,false,Observation::Live,Observation::Live),Decision::Abort(p::PROTOCOL));
}
#[test] fn single_absolute_deadline_and_overflow_no_reopening(){
    let s=start();assert_eq!(s.check(NOW+g::GRACE_MS-1,true,true,CLEAN,CLEAN),Decision::ReportClean);
    assert_eq!(s.check(NOW+g::GRACE_MS,true,true,CLEAN,CLEAN),Decision::Abort(p::TIMEOUT));
    assert_eq!(s.check(NOW+g::GRACE_MS+100,true,true,Observation::Live,CLEAN),Decision::Abort(p::TIMEOUT));
    assert!(matches!(GracefulRetirement::begin(&request(),IDS,WEB,NET,true,true,true,u64::MAX-1),Err(p::TIMEOUT)));
}
