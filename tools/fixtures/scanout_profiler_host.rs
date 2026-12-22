//! Compile the real profiler and trace with host-only clock and output shims.
#![allow(dead_code)]
extern crate alloc;
extern crate self as libdunit;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

#[path = "../../userspace/system_apps/gui_server/src/performance.rs"]
mod performance;
#[path = "../../userspace/system_apps/gui_server/src/scanout_diagnostics.rs"]
mod scanout_diagnostics;

static ALLOCATIONS: AtomicU64 = AtomicU64::new(0);
static CLOCKS: AtomicU64 = AtomicU64::new(0);
static SERIAL: AtomicU64 = AtomicU64::new(0);
static WORK_REPORTS: AtomicU64 = AtomicU64::new(0);
static TIMED_REPORTS: AtomicU64 = AtomicU64::new(0);
struct CountAlloc;
unsafe impl GlobalAlloc for CountAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Relaxed);
        System.alloc(layout)
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        System.dealloc(ptr, layout);
    }
}
#[global_allocator]
static ALLOC: CountAlloc = CountAlloc;

pub fn println(text: &str) {
    SERIAL.fetch_add(1, Relaxed);
    if text.starts_with("[SCANOUT-WORK] ") {
        WORK_REPORTS.fetch_add(1, Relaxed);
        if text.contains("timed_presents=1 present_ns=1 ") {
            TIMED_REPORTS.fetch_add(1, Relaxed);
        }
    }
}

mod frame_runtime {
    pub fn monotonic_ns() -> Result<u64, ()> {
        Ok(super::CLOCKS.fetch_add(1, super::Relaxed))
    }
}

#[derive(Default)]
pub struct SystemStats {
    pub ipc_queued_messages: u64,
    pub process_ready: u64,
}
pub fn get_system_stats(_: &mut SystemStats) -> i64 {
    0
}

#[cfg(not(test))]
fn main() {
    let before = ALLOCATIONS.load(Relaxed);
    let mut profiler = performance::Profiler::new(false);
    profiler.configure_scanout(false);
    for _ in 0..10_000 {
        assert_eq!(profiler.stamp(), None);
        profiler.present(None, 42, true);
        profiler.present_legacy(None, 42, true, 168, true);
        profiler.scanout_present(Some([1, 2, 6, 7]), 10, 10, scanout_diagnostics::Backing::Same);
        profiler.scanout_frame(false, true, true, true);
        profiler.frame();
    }
    assert_eq!(ALLOCATIONS.load(Relaxed), before);
    assert_eq!(CLOCKS.load(Relaxed), 0);
    assert_eq!(SERIAL.load(Relaxed), 0);
    // Checking a live diagnostic control prevents a vacuous serial assertion.
    profiler.configure(true);
    profiler.configure_scanout(true);
    let start = profiler.stamp();
    profiler.present(start, 100, true);
    profiler.scanout_present(None, 10, 10, scanout_diagnostics::Backing::Initial);
    profiler.scanout_frame(false, true, true, false);
    assert_eq!(WORK_REPORTS.load(Relaxed), 2);
    assert_eq!(TIMED_REPORTS.load(Relaxed), 1);
    assert_eq!(CLOCKS.load(Relaxed), 2);
    profiler.configure(false);
    profiler.configure_scanout(false);
    profiler.scanout_frame(true, false, false, false);
    assert_eq!(WORK_REPORTS.load(Relaxed), 2);
}
