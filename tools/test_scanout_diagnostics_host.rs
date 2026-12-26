#[path = "../userspace/system_apps/gui_server/src/scanout_diagnostics.rs"]
mod scanout_diagnostics;

use scanout_diagnostics::{Backing, Trace};

fn frame(trace: &mut Trace, log: &mut Vec<String>, overlay: bool, cursor: bool, direct: bool, paints: bool) {
    trace.frame(overlay, cursor, direct, paints, |event| log.push(event.to_string()));
}

#[test]
fn opening_edge_cuts_before_the_overlay_paint_and_present() {
    let mut trace = Trace::default();
    let mut log = Vec::new();
    trace.present(true, None);
    trace.direct_present(&[], 1920, 1080, Backing::Initial);
    frame(&mut trace, &mut log, false, false, true, false);
    frame(&mut trace, &mut log, false, true, true, false);
    frame(&mut trace, &mut log, false, true, true, false);
    trace.present(false, None);
    trace.present(true, None);
    frame(&mut trace, &mut log, true, true, false, true);

    assert_eq!(log.len(), 4);
    assert_eq!(log[0], "seq=0 event=start frames=0 cursor=0 paints=0 presents=0 accepted=0 direct_presents=0 logical_pixels=0 timed_presents=0 present_ns=0 repack_bytes=0 legacy_requested_bytes=0 legacy_accepted_bytes=0");
    assert_eq!(log[1], "seq=1 event=promote frames=1 cursor=0 paints=0 presents=1 accepted=1 direct_presents=1 logical_pixels=2073600 timed_presents=0 present_ns=0 repack_bytes=0 legacy_requested_bytes=0 legacy_accepted_bytes=0 rect=0,0,1920,1080 full=1 backing=initial");
    assert_eq!(log[2], "seq=2 event=overlay-open frames=3 cursor=2 paints=0 presents=1 accepted=1 direct_presents=1 logical_pixels=2073600 timed_presents=0 present_ns=0 repack_bytes=0 legacy_requested_bytes=0 legacy_accepted_bytes=0");
    assert_eq!(log[3], "seq=3 event=demote frames=4 cursor=3 paints=1 presents=3 accepted=2 direct_presents=1 logical_pixels=2073600 timed_presents=0 present_ns=0 repack_bytes=0 legacy_requested_bytes=0 legacy_accepted_bytes=0");
}

#[test]
fn repromotion_and_later_patch_report_the_submitted_rectangle() {
    let mut trace = Trace::default();
    let mut log = Vec::new();
    frame(&mut trace, &mut log, true, false, false, true);
    trace.present(true, None);
    trace.direct_present(&[], 1920, 1080, Backing::Initial);
    frame(&mut trace, &mut log, false, false, true, false);
    trace.present(true, None);
    trace.direct_present(&[[800, 400, 160, 100]], 1920, 1080, Backing::Same);
    frame(&mut trace, &mut log, false, false, true, false);
    assert!(log[2].starts_with("seq=2 event=overlay-close frames=1 "));
    assert!(log[3].ends_with("logical_pixels=2073600 timed_presents=0 present_ns=0 repack_bytes=0 legacy_requested_bytes=0 legacy_accepted_bytes=0 rect=0,0,1920,1080 full=1 backing=initial"));
    assert!(log[4].ends_with("logical_pixels=2089600 timed_presents=0 present_ns=0 repack_bytes=0 legacy_requested_bytes=0 legacy_accepted_bytes=0 rect=800,400,160,100 full=0 backing=same"));
}

#[test]
fn idle_frames_are_in_memory_only_and_overflow_is_visible_once() {
    let mut trace = Trace::default();
    let mut log = Vec::new();
    for _ in 0..10_000 {
        frame(&mut trace, &mut log, false, false, false, false);
    }
    assert_eq!(log.len(), 1);
    for i in 0..100 {
        frame(&mut trace, &mut log, i % 2 == 0, false, false, false);
    }
    assert_eq!(log.len(), 33);
    assert_eq!(log.iter().filter(|line| line.contains("event=overflow")).count(), 1);
}

#[test]
fn duplicate_transfers_cannot_silently_replace_the_first_rectangle() {
    let mut trace = Trace::default();
    let mut log = Vec::new();
    trace.present(true, None);
    trace.direct_present(&[], 1920, 1080, Backing::Initial);
    trace.present(true, None);
    trace.direct_present(&[[800, 400, 160, 100]], 1920, 1080, Backing::Same);
    frame(&mut trace, &mut log, false, false, true, false);
    assert_eq!(log.len(), 1);
    assert!(log[0].contains("event=overflow"));
}

#[test]
fn replacement_is_reported_as_distinct_from_initial_and_retained() {
    let mut trace = Trace::default();
    let mut log = Vec::new();
    trace.present(true, None);
    trace.direct_present(&[], 1920, 1080, Backing::Initial);
    frame(&mut trace, &mut log, false, false, true, false);
    trace.present(true, None);
    trace.direct_present(&[], 1920, 1080, Backing::Replaced);
    frame(&mut trace, &mut log, false, false, true, false);
    assert!(log[2].starts_with("seq=2 event=direct-present "));
    assert!(log[2].ends_with("logical_pixels=4147200 timed_presents=0 present_ns=0 repack_bytes=0 legacy_requested_bytes=0 legacy_accepted_bytes=0 rect=0,0,1920,1080 full=1 backing=replaced"));
}

#[test]
fn timing_counts_successful_observed_calls_and_respects_the_overlay_edge() {
    let mut trace = Trace::default();
    let mut log = Vec::new();
    trace.present(true, Some(12));
    trace.direct_present(&[], 1920, 1080, Backing::Initial);
    frame(&mut trace, &mut log, false, false, true, false);

    trace.present(false, Some(99));
    trace.present(true, None);
    trace.present(true, Some(25));
    trace.present(true, Some(0));
    frame(&mut trace, &mut log, true, false, false, true);

    assert!(log[1].contains("accepted=1 direct_presents=1 logical_pixels=2073600 timed_presents=1 present_ns=12 repack_bytes=0 legacy_requested_bytes=0 legacy_accepted_bytes=0"));
    assert!(log[2].contains("event=overlay-open frames=1 "));
    assert!(log[2].ends_with("timed_presents=1 present_ns=12 repack_bytes=0 legacy_requested_bytes=0 legacy_accepted_bytes=0"));
    assert!(log[3].contains("event=demote frames=2 "));
    assert!(log[3].contains("presents=5 accepted=4 "));
    assert!(log[3].ends_with("timed_presents=3 present_ns=37 repack_bytes=0 legacy_requested_bytes=0 legacy_accepted_bytes=0"));
}

#[test]
fn legacy_copy_bytes_count_real_repack_and_distinct_call_outcomes_at_the_edge() {
    let mut trace = Trace::default();
    let mut log = Vec::new();
    trace.present(true, None);
    trace.direct_present(&[], 1920, 1080, Backing::Initial);
    frame(&mut trace, &mut log, false, false, true, false);
    trace.present(false, None);
    trace.legacy_present(32, true, false); // copied before a failed attempt
    trace.present(true, None);
    trace.legacy_present(80, false, true); // contiguous back buffer, no repack
    frame(&mut trace, &mut log, true, false, false, true);
    assert!(log[2].contains("event=overlay-open"));
    assert!(log[2].ends_with("repack_bytes=0 legacy_requested_bytes=0 legacy_accepted_bytes=0"));
    assert!(log[3].contains("event=demote"));
    assert!(log[3].ends_with("repack_bytes=32 legacy_requested_bytes=112 legacy_accepted_bytes=80"));
}

#[test]
fn legacy_copy_counter_overflow_cannot_be_reported_as_a_saturated_measurement() {
    if usize::BITS < 64 {
        return;
    }
    let mut trace = Trace::default();
    let mut log = Vec::new();
    frame(&mut trace, &mut log, false, false, false, false);
    trace.legacy_present(usize::MAX - 3, true, true);
    frame(&mut trace, &mut log, false, false, false, true);
    trace.legacy_present(4, false, true);
    frame(&mut trace, &mut log, true, false, false, true);
    frame(&mut trace, &mut log, false, false, false, false);
    assert_eq!(log.iter().filter(|row| row.contains("event=overflow")).count(), 1);
    assert!(!log.iter().any(|row| row.contains("event=overlay-close")));
}

#[test]
fn multi_region_submission_reports_exact_list_not_bounding_rectangle() {
    let mut trace = Trace::default();
    let mut log = Vec::new();
    trace.present(true, None);
    trace.direct_present(&[], 1920, 1080, Backing::Initial);
    frame(&mut trace, &mut log, false, false, true, false);
    trace.present(true, None);
    trace.direct_present(&[[64,64,64,64],[1680,880,64,64]], 1920,1080,Backing::Retained);
    frame(&mut trace,&mut log,false,false,true,false);
    assert!(log[2].contains("logical_pixels=2081792 "));
    assert!(log[2].ends_with("rects=64,64,64,64;1680,880,64,64 full=0 backing=retained"));
}

#[test]
fn overlimit_or_out_of_bounds_regions_are_not_silently_reported() {
    for damage in [vec![[0,0,1,1];17],vec![[u32::MAX,0,1,1]]] {
        let mut trace=Trace::default();
        let mut log=Vec::new();
        trace.present(true,None);
        trace.direct_present(&damage,1920,1080,Backing::Retained);
        frame(&mut trace,&mut log,false,false,true,false);
        assert_eq!(log.len(),1);
        assert!(log[0].contains("event=overflow"));
    }
}
