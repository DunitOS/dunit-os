// Standalone host test compiles the actual pure supervisor and shared wire,
// without a host networking or process shim.
extern crate self as libdunit;
#[path = "../../../userspace/libdunit/src/private_wing_dwm_fixture.rs"]
pub mod private_wing_dwm_fixture;
#[path = "../../../userspace/system_apps/init/src/cohort_dwm_policy.rs"]
mod policy;
use private_wing_dwm_fixture as w;
use policy::{Event, Tracker};

fn frame(op:u16,pid:u32,kind:i32,code:i32,flags:u32)->[u8;w::FRAME_LEN] {
    w::Frame::new(op,pid,kind,code,flags).encode()
}
fn ready()->[u8;w::FRAME_LEN]{frame(w::READY,7,0,0,0)}
fn spawn()->[u8;w::FRAME_LEN]{frame(w::SPAWNED,12,0,0,0)}
fn boot()->[u8;w::FRAME_LEN]{frame(w::BOOTSTRAPPED,12,0,0,w::VERIFIED)}
fn reap()->[u8;w::FRAME_LEN]{frame(w::REAPED,12,0,0,w::VERIFIED)}
fn start(t:&mut Tracker){assert_eq!(t.accept(&ready()),Event::Ready);assert_eq!(t.accept(&spawn()),Event::Spawned(12));}

#[test] fn exact_catalog_only(){
    let text=format!("format=1\ndwm=\"{}\"\nui=\"{}\"\nweb=\"{}\"\nnetwork=\"{}\"\n",w::DWM,w::UI,w::WEB,w::NETWORK);
    assert!(policy::exact_catalog(&text));
    for changed in [text.replace(w::UI,"/system/libexec/arbitrary"),text.replace(w::DWM,"/app/gui_server"),format!("{text}scope=2\n"),format!("{text}format=1\n"),text.replace("format=1","format=2"),text.replace("network=","other=")] { assert!(!policy::exact_catalog(&changed)); }
}
#[test] fn exact_positive_lifecycle(){
    let mut t=Tracker::new(7);assert!(!t.ready_for_select());assert!(!t.finished());assert!(t.ui_pid().is_none());
    start(&mut t);assert_eq!(t.ui_pid(),Some(12));assert!(!t.ready_for_select());assert_eq!(t.accept(&boot()),Event::Bootstrapped(12));assert!(t.ready_for_select());
    assert_eq!(t.accept(&reap()),Event::Reaped{pid:12,kind:0,code:0});assert!(t.ui_reaped());assert!(t.finished());assert!(!t.no_ui());assert!(!t.ready_for_select());
}
#[test] fn wrong_ready_owner(){let mut t=Tracker::new(7);assert_eq!(t.accept(&frame(w::READY,8,0,0,0)),Event::Invalid);assert_eq!(t.accept(&ready()),Event::Invalid);assert!(!t.ready_for_select());}
#[test] fn wrong_order_and_duplicate(){
    for packet in [spawn(),boot(),reap(),frame(w::CANCEL,0,0,0,0)] {let mut t=Tracker::new(7);assert_eq!(t.accept(&packet),Event::Invalid);assert!(!t.ready_for_select());}
    let mut t=Tracker::new(7);assert_eq!(t.accept(&ready()),Event::Ready);assert_eq!(t.accept(&ready()),Event::Invalid);assert_eq!(t.accept(&spawn()),Event::Invalid);assert!(t.ui_pid().is_none());
    let mut t=Tracker::new(7);start(&mut t);assert_eq!(t.accept(&spawn()),Event::Invalid);assert_eq!(t.accept(&boot()),Event::Invalid);assert_eq!(t.accept(&reap()),Event::Reaped{pid:12,kind:0,code:0});assert!(t.ui_reaped());
}
#[test] fn same_dwm_or_reserved_pid_rejected(){for pid in [0,1,7,u32::MAX]{let mut t=Tracker::new(7);t.accept(&ready());assert_eq!(t.accept(&frame(w::SPAWNED,pid,0,0,0)),Event::Invalid);assert!(t.ui_pid().is_none());}}
#[test] fn wrong_boot_or_reap_never_registers_pid(){let mut t=Tracker::new(7);start(&mut t);assert_eq!(t.accept(&frame(w::BOOTSTRAPPED,13,0,0,w::VERIFIED)),Event::Invalid);assert_eq!(t.accept(&frame(w::REAPED,13,0,0,w::VERIFIED)),Event::Invalid);assert!(!t.finished());assert_eq!(t.accept(&reap()),Event::Reaped{pid:12,kind:0,code:0});}
#[test] fn failure_without_child_is_not_reap(){let mut t=Tracker::new(7);t.accept(&ready());assert_eq!(t.accept(&frame(w::FAILURE,0,0,-13,0)),Event::FailedNoUi(-13));assert!(t.finished());assert!(t.no_ui());assert!(!t.ui_reaped());assert_eq!(t.accept(&spawn()),Event::Invalid);}
#[test] fn exact_failure_owned_requires_actual_reap(){let mut t=Tracker::new(7);start(&mut t);assert_eq!(t.accept(&frame(w::FAILURE,12,0,-5,0)),Event::FailedOwned{pid:12,code:-5});assert!(!t.finished());assert_eq!(t.accept(&boot()),Event::Invalid);assert_eq!(t.accept(&frame(w::REAPED,12,0,-9,w::VERIFIED)),Event::Reaped{pid:12,kind:0,code:-9});}
#[test] fn prepared_and_fault_wait_status_valid(){for (kind,code) in [(-2,0),(3,-1),(0,-9)]{let mut t=Tracker::new(7);start(&mut t);assert_eq!(t.accept(&frame(w::REAPED,12,kind,code,w::VERIFIED)),Event::Reaped{pid:12,kind,code});}}
#[test] fn exact_wire_shapes(){
    for i in [0,4,24,31]{let mut bad=boot();bad[i]^=1;assert!(w::Frame::decode(&bad).is_none());}
    assert!(w::Frame::decode(&boot()[..31]).is_none());
    for f in [frame(w::BOOTSTRAPPED,12,0,0,0),frame(w::REAPED,12,-1,0,1),frame(w::REAPED,12,-2,3,1),frame(w::REAPED,12,0,0,0),frame(w::FAILURE,12,0,0,0),frame(w::CANCEL,0,0,1,0)] {assert!(w::Frame::decode(&f).is_none());}
    assert_eq!(w::Frame::decode(&frame(w::CANCEL,0,0,0,0)),Some(w::Frame::new(w::CANCEL,0,0,0,0)));
}

#[test] fn expired_selection_never_reopens_but_real_owner_can_reap(){
    // The supervisor latches a closed gate before draining reports when its
    // real monotonic phase deadline expires. Late READY/SPAWNED/BOOTSTRAPPED
    // can still record exact actual owner identity for cleanup only.
    for expired_after in 0..3 {
        let mut t=Tracker::new(7);
        if expired_after==0 {t.close_selection();}
        assert_eq!(t.accept(&ready()),Event::Ready);
        if expired_after==1 {t.close_selection();}
        assert_eq!(t.accept(&spawn()),Event::Spawned(12));
        if expired_after==2 {t.close_selection();}
        assert_eq!(t.accept(&boot()),Event::Bootstrapped(12));
        assert!(t.bootstrap_reported());assert!(!t.ready_for_select());
        assert_eq!(t.accept(&reap()),Event::Reaped{pid:12,kind:0,code:0});
        assert!(t.ui_reaped());assert!(!t.ready_for_select());
    }
}

#[test] fn reserved_dwm_pid_and_report_metadata_rejected(){
    let mut t=Tracker::new(u32::MAX);
    assert_eq!(t.accept(&frame(w::READY,u32::MAX,0,0,0)),Event::Invalid);
    assert_eq!(t.accept(&ready()),Event::Invalid);
    for op in [w::READY,w::SPAWNED,w::BOOTSTRAPPED,w::REAPED,w::FAILURE,w::CANCEL] {
        let flags=if matches!(op,w::BOOTSTRAPPED|w::REAPED){w::VERIFIED}else{0};
        let code=if op==w::FAILURE{-13}else{0};
        assert!(w::Frame::decode(&frame(op,u32::MAX,0,code,flags)).is_none());
    }
}
