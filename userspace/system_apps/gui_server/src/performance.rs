//! Opt-in aggregate diagnostics, never a per-event serial trace.
//! Guest timings use the monotonic clock, which has a PIT fallback. Successful
//! display calls measure guest publication, before physical scanout.
const REPORT_FRAMES: u64 = 128;
const STAGES: usize = 7;
const NS_PER_MS: u64 = 1_000_000;
const TIMING_BINS: usize = 65;
const WORK_STAGES: [Stage; 5] = [
    Stage::Pump, Stage::Input, Stage::Compose, Stage::Present, Stage::FrameDone,
];

struct Histogram {
    bins: [u16; TIMING_BINS],
    max_ns: u64,
}

impl Default for Histogram {
    fn default() -> Self {
        Self { bins: [0; TIMING_BINS], max_ns: 0 }
    }
}

impl Histogram {
    fn record(&mut self, ns: u64) {
        let bucket = ns.div_ceil(NS_PER_MS).min((TIMING_BINS - 1) as u64) as usize;
        self.bins[bucket] += 1;
        self.max_ns = self.max_ns.max(ns);
    }
}

#[derive(Default)]
struct Cadence {
    work: Histogram,
    gaps: Histogram,
    work_late: u64,
    gaps_over_two_periods: u64,
    presented: u64,
    current: Option<u64>,
    previous: Option<u64>,
}

impl Cadence {
    fn frame(&mut self, work_ns: Option<u64>, budget_ns: u64) {
        if let Some(ns) = work_ns {
            self.work.record(ns);
            self.work_late += u64::from(ns > budget_ns);
        }
        let current = self.current.take();
        if let Some(ns) = current {
            self.presented += 1;
            if let Some(gap) = self.previous.and_then(|last| ns.checked_sub(last)) {
                self.gaps.record(gap);
                self.gaps_over_two_periods += u64::from(gap > 2 * budget_ns);
            }
        }
        self.previous = current;
    }
}

#[derive(Clone, Copy)]
pub enum Stage {
    Work,
    Pump,
    Input,
    Compose,
    Present,
    FrameDone,
    Sleep,
}
#[derive(Default)]
struct WorkBreakdown {
    frame: u64,
    early_ns: u64,
    stages_ns: [u64; WORK_STAGES.len()],
}
#[derive(Default)]
struct Sample {
    frames: u64,
    cadence: Cadence,
    elapsed: [u64; STAGES],
    max_work: u64,
    max_work_breakdown: WorkBreakdown,
    max_sleep: u64,
    pointer: u64,
    wheel: u64,
    lost: u64,
    keys: u64,
    ipc_rx: u64,
    ipc_qmax: u64,
    ready_max: u64,
    full: u64,
    partial: u64,
    blocked: u64,
    present_calls: u64,
    present_pixels: u64,
    commit_wakes: u64,
    partial_present_frames: u64,
    partial_texture_pixels: u64,
    clock_failures: u64,
}
pub struct Profiler {
    enabled: bool,
    sequence: u64,
    sample: Sample,
    scanout: Option<alloc::boxed::Box<crate::scanout_diagnostics::Trace>>,
    input_work_ns: u64,
    work_stage_start: [u64; WORK_STAGES.len()],
    input_work_stages: [u64; WORK_STAGES.len()],
}
impl Profiler {
    pub fn new(enabled: bool) -> Self {
        Self {
            enabled,
            sequence: 0,
            sample: Sample::default(),
            scanout: None,
            input_work_ns: 0,
            work_stage_start: [0; WORK_STAGES.len()],
            input_work_stages: [0; WORK_STAGES.len()],
        }
    }
    pub fn configure(&mut self, enabled: bool) {
        if enabled != self.enabled {
            self.enabled = enabled;
            self.sample = Sample::default();
            self.input_work_ns = 0;
            self.work_stage_start = [0; WORK_STAGES.len()];
            self.input_work_stages = [0; WORK_STAGES.len()];
        }
    }
    pub fn begin_work(&mut self) {
        if self.enabled {
            self.work_stage_start = WORK_STAGES.map(|stage| self.sample.elapsed[stage as usize]);
        }
    }
    fn work_stage_deltas(&self) -> [u64; WORK_STAGES.len()] {
        core::array::from_fn(|index| {
            self.sample.elapsed[WORK_STAGES[index] as usize]
                .saturating_sub(self.work_stage_start[index])
        })
    }
    fn record_input_work(&mut self, start: u64, end: Option<u64>) {
        if let Some(elapsed) = end.and_then(|end| end.checked_sub(start)) {
            self.input_work_ns = elapsed;
            self.input_work_stages = self.work_stage_deltas();
        } else {
            self.sample.clock_failures += 1;
        }
    }
    fn finish_work_sample(&mut self, start: u64, end: Option<u64>, interval_ms: u32) {
        // Charge the early input pass to this frame while excluding its wait.
        let early_ns = core::mem::take(&mut self.input_work_ns);
        let early_stages = core::mem::take(&mut self.input_work_stages);
        let start = start.checked_sub(early_ns);
        let elapsed = start.zip(end).and_then(|(start, end)| end.checked_sub(start));
        if elapsed.is_some_and(|elapsed| elapsed > self.sample.cadence.work.max_ns) {
            let mut stages_ns = self.work_stage_deltas();
            for (stage, early) in stages_ns.iter_mut().zip(early_stages) {
                *stage = stage.saturating_add(early);
            }
            self.sample.max_work_breakdown = WorkBreakdown {
                frame: self.sample.frames + 1,
                early_ns,
                stages_ns,
            };
        }
        self.record(Stage::Work, start, end);
        self.sample.cadence.frame(elapsed, u64::from(interval_ms) * NS_PER_MS);
    }
    fn record(&mut self, stage: Stage, start: Option<u64>, end: Option<u64>) -> u64 {
        if !self.enabled {
            return 0;
        }
        match start.zip(end).and_then(|(a, b)| b.checked_sub(a)) {
            Some(delta) => {
                self.sample.elapsed[stage as usize] =
                    self.sample.elapsed[stage as usize].saturating_add(delta);
                match stage {
                    Stage::Work => self.sample.max_work = self.sample.max_work.max(delta),
                    Stage::Sleep => self.sample.max_sleep = self.sample.max_sleep.max(delta),
                    _ => {}
                }
                delta
            }
            None => {
                self.sample.clock_failures += 1;
                0
            }
        }
    }
    pub fn pointer(&mut self, wheel: i32, lost: bool) {
        if self.enabled {
            self.sample.pointer += 1;
            self.sample.wheel += u64::from(wheel != 0);
            self.sample.lost += u64::from(lost);
        }
    }
    pub fn key(&mut self) {
        if self.enabled {
            self.sample.keys += 1;
        }
    }
    pub fn ipc_packet(&mut self) {
        if self.enabled {
            self.sample.ipc_rx += 1;
        }
    }
    pub fn commit_wake(&mut self) {
        if self.enabled {
            self.sample.commit_wakes += 1;
        }
    }
    pub fn collecting(&self) -> bool {
        self.enabled
    }
    pub fn partial_present(&mut self, texture_pixels: u64) {
        if self.enabled {
            self.sample.partial_present_frames += 1;
            self.sample.partial_texture_pixels = self.sample.partial_texture_pixels
                .saturating_add(texture_pixels);
        }
    }
    pub fn composition(&mut self, partial: bool, blocked: bool) {
        if self.enabled {
            self.sample.partial += u64::from(partial);
            self.sample.full += u64::from(!partial);
            self.sample.blocked += u64::from(blocked);
        }
    }
    fn presentation(&mut self, pixels: u64) {
        if self.enabled {
            self.sample.present_calls += 1;
            self.sample.present_pixels = self.sample.present_pixels.saturating_add(pixels);
        }
    }
    fn queue_sample(&mut self, queued: u64, ready: u64) {
        if self.enabled {
            self.sample.ipc_qmax = self.sample.ipc_qmax.max(queued);
            self.sample.ready_max = self.sample.ready_max.max(ready);
        }
    }
    fn frame_complete(&mut self) -> bool {
        if !self.enabled {
            return false;
        }
        self.sample.frames += 1;
        self.sample.frames >= REPORT_FRAMES
    }
    fn reset(&mut self) {
        self.sequence += 1;
        self.sample = Sample::default();
    }
}
#[cfg(not(test))]
impl Profiler {
    /// Disabled instrumentation performs no clock syscall.
    pub fn stamp(&self) -> Option<u64> {
        self.enabled.then(crate::frame_runtime::monotonic_ns).and_then(Result::ok)
    }
    pub fn finish(&mut self, stage: Stage, start: Option<u64>) {
        if self.enabled {
            self.record(stage, start, self.stamp());
        }
    }
    /// Composition includes partial presents; subtract the separately measured
    /// present intervals so compose_ms and present_ms are not double-counted.
    pub fn begin_compose(&self) -> (Option<u64>, u64) {
        (self.stamp(), self.sample.elapsed[Stage::Present as usize])
    }
    pub fn finish_compose(&mut self, mark: (Option<u64>, u64)) {
        if !self.enabled {
            return;
        }
        let total = self.record(Stage::Compose, mark.0, self.stamp());
        let present = self.sample.elapsed[Stage::Present as usize].saturating_sub(mark.1);
        self.sample.elapsed[Stage::Compose as usize] -= total.min(present);
    }
    pub fn finish_input_work(&mut self, start: u64) {
        if self.enabled {
            self.record_input_work(start, self.stamp());
        }
    }
    pub fn finish_work(&mut self, start: u64, interval_ms: u32) {
        if self.enabled {
            self.finish_work_sample(start, self.stamp(), interval_ms);
        }
    }
    pub fn present(&mut self, start: Option<u64>, pixels: u64, succeeded: bool) {
        self.record_present(start, pixels, succeeded, None);
    }
    pub fn present_legacy(
        &mut self, start: Option<u64>, pixels: u64, succeeded: bool, payload_bytes: usize, repacked: bool,
    ) {
        self.record_present(start, pixels, succeeded, Some((payload_bytes, repacked)));
    }
    fn record_present(
        &mut self, start: Option<u64>, pixels: u64, succeeded: bool, legacy: Option<(usize, bool)>,
    ) {
        if self.enabled {
            let end = self.stamp();
            self.record(Stage::Present, start, end);
            self.presentation(pixels);
            if let Some(trace) = &mut self.scanout {
                // Reuse the two existing opt-in monotonic samples. A failed
                // stamp or a backwards clock does not count as a zero-time call.
                let elapsed = start.zip(end).and_then(|(start, end)| end.checked_sub(start));
                trace.present(succeeded, elapsed);
                if let Some((bytes, repacked)) = legacy {
                    trace.legacy_present(bytes, repacked, succeeded);
                }
            }
            if succeeded {
                self.sample.cadence.current = end;
            }
        }
    }
    pub fn configure_scanout(&mut self, enabled: bool) {
        if enabled != self.scanout.is_some() {
            self.scanout = enabled.then(|| alloc::boxed::Box::new(crate::scanout_diagnostics::Trace::default()));
        }
    }
    pub fn scanout_present(&mut self, damage: Option<[u32; 4]>, width: u32, height: u32,
                           backing: crate::scanout_diagnostics::Backing) {
        if let Some(trace) = &mut self.scanout {
            trace.direct_present(damage, width, height, backing);
        }
    }
    pub fn scanout_frame(&mut self, overlay: bool, cursor: bool, direct: bool, painted: bool) {
        if let Some(trace) = &mut self.scanout {
            trace.frame(overlay, cursor, direct, painted, |e| {
                libdunit::println(&alloc::format!("[SCANOUT-WORK] {e}"));
            });
        }
    }
    /// Snapshots are global IPC backlog, sampled at frame boundaries, not an
    /// exact per-client queue peak. Pointer queue depth is not exposed by ABI.
    pub fn queues(&mut self) {
        if !self.enabled {
            return;
        }
        let mut stats = libdunit::SystemStats::default();
        if libdunit::get_system_stats(&mut stats) >= 0 {
            self.queue_sample(stats.ipc_queued_messages, stats.process_ready);
        }
    }
    pub fn frame(&mut self) {
        if !self.frame_complete() {
            return;
        }
        self.emit();
    }
    fn emit(&mut self) {
        use core::fmt::Write;

        let s = &self.sample;
        let ms = |stage: Stage| s.elapsed[stage as usize] / NS_PER_MS;
        libdunit::println(&alloc::format!(
            "[PERF-SERVER] seq={} frames={} work_ms={} pump_ms={} input_ms={} compose_ms={} present_ms={} done_ms={} sleep_ms={} max_work_ms={} max_sleep_ms={} pointer={} wheel={} lost={} keys={} ipc_rx={} ipc_qmax={} ready_max={} full={} partial={} blocked={} present_calls={} present_pixels={} clock_failures={} commit_wakes={} partial_present_frames={} partial_texture_pixels={}",
            self.sequence,s.frames,ms(Stage::Work),ms(Stage::Pump),ms(Stage::Input),ms(Stage::Compose),ms(Stage::Present),ms(Stage::FrameDone),ms(Stage::Sleep),s.max_work/NS_PER_MS,s.max_sleep/NS_PER_MS,s.pointer,s.wheel,s.lost,s.keys,s.ipc_rx,s.ipc_qmax,s.ready_max,s.full,s.partial,s.blocked,s.present_calls,s.present_pixels,s.clock_failures,s.commit_wakes,s.partial_present_frames,s.partial_texture_pixels));
        let c = &s.cadence;
        let mut line = alloc::format!(
            "[PERF-CADENCE] seq={} frames={} presented={} work_late={} gaps_over_two_periods={} work_max_ns={} gap_max_ns={} work_bins=",
            self.sequence, s.frames, c.presented, c.work_late, c.gaps_over_two_periods,
            c.work.max_ns, c.gaps.max_ns);
        append_bins(&mut line, &c.work.bins);
        line.push_str(" gap_bins=");
        append_bins(&mut line, &c.gaps.bins);
        let peak = &s.max_work_breakdown;
        let [pump, input, compose, present, done] = peak.stages_ns;
        let other = c.work.max_ns.saturating_sub(peak.stages_ns.iter().sum());
        let _ = write!(
            line,
            " max_work_frame={} max_work_early_ns={} max_work_pump_ns={} max_work_input_ns={} max_work_compose_ns={} max_work_present_ns={} max_work_done_ns={} max_work_other_ns={}",
            peak.frame, peak.early_ns, pump, input, compose, present, done, other,
        );
        libdunit::println(&line);
        self.reset();
    }
    pub fn flush(&mut self) {
        if self.enabled && self.sample.frames > 0 {
            self.emit();
        }
    }
}

#[cfg(not(test))]
fn append_bins(line: &mut alloc::string::String, bins: &[u16; TIMING_BINS]) {
    use core::fmt::Write;
    for (index, count) in bins.iter().enumerate() {
        if index != 0 {
            line.push(',');
        }
        let _ = write!(line, "{count}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn disabled_collection_has_no_activity_or_ready_report() {
        let mut p = Profiler::new(false);
        assert!(p.scanout.is_none());
        p.pointer(2, true);
        p.presentation(80);
        p.key();
        p.ipc_packet();
        p.commit_wake();
        p.partial_present(100);
        p.composition(false, true);
        p.queue_sample(9, 2);
        p.record(Stage::Work, Some(0), Some(100));
        for _ in 0..REPORT_FRAMES * 2 {
            assert!(!p.frame_complete());
        }
        assert_eq!((p.sample.present_calls, p.sample.present_pixels), (0, 0));
        assert_eq!(p.sample.commit_wakes, 0);
        assert_eq!(p.sample.partial_present_frames, 0);
        assert_eq!(p.sample.partial_texture_pixels, 0);
        assert_eq!(
            (
                p.sample.pointer,
                p.sample.keys,
                p.sample.elapsed[0],
                p.sample.ipc_qmax
            ),
            (0, 0, 0, 0)
        );
    }
    #[test]
    fn window_keeps_all_event_counts_and_separate_maxima_until_the_bound() {
        let mut p = Profiler::new(true);
        p.pointer(1, false);
        p.pointer(-1, true);
        p.key();
        p.key();
        p.ipc_packet();
        p.commit_wake();
        p.partial_present(100);
        p.partial_present(200);
        p.composition(false, true);
        p.composition(true, false);
        p.presentation(200);
        p.presentation(30);
        p.queue_sample(8, 3);
        p.queue_sample(2, 6);
        p.record(Stage::Work, Some(0), Some(30));
        p.record(Stage::Work, Some(30), Some(40));
        p.record(Stage::Sleep, Some(40), Some(60));
        for _ in 0..REPORT_FRAMES - 1 {
            assert!(!p.frame_complete());
        }
        assert!(p.frame_complete());
        assert_eq!(p.sample.pointer, 2);
        assert_eq!(p.sample.commit_wakes, 1);
        assert_eq!(p.sample.partial_present_frames, 2);
        assert_eq!(p.sample.partial_texture_pixels, 300);
        assert_eq!((p.sample.present_calls, p.sample.present_pixels), (2, 230));
        assert_eq!(p.sample.wheel, 2);
        assert_eq!(p.sample.lost, 1);
        assert_eq!(
            (p.sample.full, p.sample.partial, p.sample.blocked),
            (1, 1, 1)
        );
        assert_eq!((p.sample.ipc_qmax, p.sample.ready_max), (8, 6));
        assert_eq!(
            (p.sample.elapsed[0], p.sample.max_work, p.sample.max_sleep),
            (40, 30, 20)
        );
        p.reset();
        assert_eq!(p.sequence, 1);
        assert_eq!(p.sample.frames, 0);
        assert_eq!(p.sample.pointer, 0);
    }
    #[test]
    fn invalid_clock_is_reported_and_enabling_starts_a_clean_window() {
        let mut p = Profiler::new(true);
        p.record(Stage::Input, None, Some(20));
        p.record(Stage::Present, Some(20), Some(10));
        assert_eq!(p.sample.clock_failures, 2);
        assert_eq!(p.sample.elapsed[Stage::Present as usize], 0);
        p.configure(false);
        assert_eq!(p.sample.clock_failures, 0);
        p.configure(true);
        p.record(Stage::Pump, Some(10), Some(20));
        assert_eq!(p.sample.elapsed[Stage::Pump as usize], 10);
        p.record(Stage::Compose, Some(20), Some(20));
        p.record(Stage::FrameDone, Some(20), Some(20));
    }

    #[test]
    fn cadence_counts_only_consecutive_publications_in_the_same_window() {
        let mut p = Profiler::new(true);
        let budget = 16 * NS_PER_MS;
        for (work, presented) in [(2, Some(2)), (3, Some(23)), (1, None), (40, Some(140)),
                                  (4, Some(177)), (80, Some(257))] {
            p.sample.cadence.current = presented.map(|ms| ms * NS_PER_MS);
            p.sample.cadence.frame(Some(work * NS_PER_MS), budget);
        }
        let c = &p.sample.cadence;
        assert_eq!((c.presented, c.work_late, c.gaps_over_two_periods), (5, 2, 2));
        assert_eq!((c.gaps.bins[21], c.gaps.bins[37], c.gaps.bins[64]), (1, 1, 1));
        assert_eq!(c.gaps.bins.iter().sum::<u16>(), 3);
        assert_eq!(c.gaps.max_ns, 80 * NS_PER_MS);
        p.reset();
        p.sample.cadence.current = Some(300 * NS_PER_MS);
        p.sample.cadence.frame(Some(NS_PER_MS), budget);
        assert_eq!(p.sample.cadence.gaps.bins.iter().sum::<u16>(), 0);
    }

    #[test]
    fn longest_frame_accounts_for_early_work_once_and_excludes_pump_while_waiting() {
        let mut p = Profiler::new(true);
        p.record(Stage::Pump, Some(0), Some(90));
        p.begin_work();
        p.record(Stage::Input, Some(100), Some(130));
        p.record_input_work(100, Some(150));
        p.record(Stage::Pump, Some(150), Some(190));
        p.begin_work();
        p.record(Stage::Pump, Some(200), Some(215));
        p.record(Stage::Compose, Some(230), Some(275));
        p.finish_work_sample(200, Some(280), 16);
        assert!(p.sample.cadence.work.max_ns == 130);
        assert_eq!(p.sample.max_work_breakdown.frame, 1);
        assert_eq!(p.sample.max_work_breakdown.early_ns, 50);
        assert_eq!(p.sample.max_work_breakdown.stages_ns, [15, 30, 45, 0, 0]);

        p.frame_complete();
        p.begin_work();
        p.record(Stage::Compose, Some(300), Some(420));
        p.finish_work_sample(300, Some(421), 16);
        assert_eq!(p.sample.cadence.work.max_ns, 130);
        assert_eq!(p.sample.max_work_breakdown.frame, 1);
        assert_eq!(p.sample.elapsed[Stage::Work as usize], 251);
    }
}
