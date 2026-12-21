//! Bounded input service and absolute frame deadlines, independent of transport.
pub const INPUT_BATCH_LIMIT: usize = 64;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameDeadline {
    pub ns: u64,
}
impl FrameDeadline {
    pub fn new(start_ns: u64, interval_ms: u32) -> Self {
        Self {
            ns: start_ns.saturating_add(interval_ms as u64 * 1_000_000),
        }
    }
    /// Existing self-test grace for clients allowed to keep their size. Its
    /// duration is elapsed time, not a count assuming 60 rendered frames/s.
    pub fn resize_probe(start_ns: u64) -> Self {
        Self::new(start_ns, 4_000)
    }
    pub fn due(self, now_ns: u64) -> bool {
        now_ns >= self.ns
    }
}

/// Empty composition passes do not spend a presentation slot. A commit can
/// wake a stable idle scene only after the last presenting frame's interval.
pub struct PresentationPacing {
    last_present_start: Option<u64>,
}

impl PresentationPacing {
    pub const fn new() -> Self {
        Self { last_present_start: None }
    }

    pub fn commit_wake_after(
        &mut self,
        frame_start: u64,
        interval_ms: u32,
        presented: bool,
    ) -> Option<FrameDeadline> {
        if presented {
            self.last_present_start = Some(frame_start);
            None
        } else {
            self.last_present_start.map(|start| FrameDeadline::new(start, interval_ms))
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointerSample<T> {
    Queued(T),
    Stationary,
}
/// Do not invent a hover at old surface coordinates while a negotiated client
/// can already have applied CONFIGURE. Keep the last delivered point unchanged
/// when deferring; the next matching backing yields normal motion/dedup. No
/// sample is retained or replayed. Real records, focus entry and legacy input
/// retain their existing handling even if a client keeps its old size.
pub fn forward_pointer_move(
    last: (i32, i32),
    point: (i32, i32),
    stationary_same_target: bool,
    desired_size: Option<(i32, i32)>,
    committed_size: (i32, i32),
    negotiated_lifecycle: impl FnOnce() -> bool,
) -> bool {
    point != last
        && !(stationary_same_target
            && desired_size.is_some_and(|size| size != committed_size)
            && negotiated_lifecycle())
}

pub struct InputBatch {
    consumed: usize,
    finished: bool,
}
impl InputBatch {
    pub fn new() -> Self {
        Self {
            consumed: 0,
            finished: false,
        }
    }
    /// Never consumes beyond the service budget. Empty queues get exactly one
    /// stationary pass so geometry changes under an idle pointer remain visible.
    pub fn next<T, E>(
        &mut self,
        read: impl FnOnce() -> Result<Option<T>, E>,
    ) -> Result<Option<PointerSample<T>>, E> {
        if self.finished || self.consumed == INPUT_BATCH_LIMIT {
            return Ok(None);
        }
        match read()? {
            Some(event) => {
                self.consumed += 1;
                Ok(Some(PointerSample::Queued(event)))
            }
            None => {
                self.finished = true;
                Ok((self.consumed == 0).then_some(PointerSample::Stationary))
            }
        }
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn resize_probe_grace_does_not_expand_when_rendering_is_slow() {
        let start = 1_000_000_000u64;
        let deadline = super::FrameDeadline::resize_probe(start);
        for period_ms in [16u64, 500, 2000] {
            let sample = (0..=500)
                .find(|n| deadline.due(start + n * period_ms * 1_000_000))
                .unwrap();
            let elapsed = sample * period_ms;
            assert!(elapsed >= 4_000 && elapsed < 4_000 + period_ms);
            if period_ms == 500 {
                assert_eq!(sample, 8);
            }
        }
        assert!(!deadline.due(start + 3_999_000_000));
        assert!(deadline.due(start + 4_000_000_000));
    }

    use super::*;
    use std::collections::VecDeque;
    #[test]
    fn deadline_charges_work_instead_of_adding_another_period() {
        let d = FrameDeadline::new(100_000_000, 16);
        assert!(!d.due(115_000_000));
        assert!(d.due(116_000_000));
        assert!(d.due(140_000_000));
        let next = FrameDeadline::new(140_000_000, 16);
        assert_eq!(next.ns, 156_000_000);
    }
    #[test]
    fn deadline_saturates_without_wrapping() {
        assert_eq!(FrameDeadline::new(u64::MAX - 3, 16).ns, u64::MAX);
    }
    #[test]
    fn only_an_idle_pass_can_wake_on_a_commit_without_spending_the_rate_budget() {
        let mut pacing = PresentationPacing::new();
        assert_eq!(pacing.commit_wake_after(0, 16, false), None);
        assert_eq!(pacing.commit_wake_after(5_000_000, 16, true), None);
        let earliest = pacing.commit_wake_after(18_000_000, 16, false).unwrap();
        assert!(!earliest.due(20_999_999));
        assert!(earliest.due(21_000_000));
        let next_idle = pacing.commit_wake_after(32_000_000, 16, false).unwrap();
        assert_eq!(next_idle, earliest);
        assert_eq!(pacing.commit_wake_after(33_000_000, 16, true), None);
    }
    #[test]
    fn stationary_resize_defers_old_coordinates_and_reports_committed_point_once() {
        let old_size = (640, 400);
        let new_size = (1916, 1022);
        let mut last = (200, 111);
        let mut sent = Vec::new();
        for (point, desired, committed) in [
            ((166, 71), Some(new_size), old_size),
            ((166, 71), Some(new_size), old_size),
            // Lifecycle normally clears desired_size on matching backing.
            ((498, 183), None, new_size),
            ((498, 183), None, new_size),
        ] {
            if forward_pointer_move(last, point, true, desired, committed, || true) {
                sent.push(point);
                last = point;
            }
        }
        assert_eq!(sent, [(498, 183)]);
    }

    #[test]
    fn cancelling_to_the_committed_size_does_not_suspend_stationary_motion() {
        let backing = (640, 400);
        let last = (200, 111);
        let next = (201, 111);
        // Cancellation may still have a configure token to supersede, but
        // equal dimensions are not an unsafe coordinate transition.
        assert!(forward_pointer_move(last, next, true, Some(backing), backing, || {
            panic!("a size match does not require checking negotiation")
        }));
        assert!(!forward_pointer_move(next, next, true, None, backing, || true));
        assert!(!forward_pointer_move(last, next, true, Some((800, 400)), backing, || true));
    }

    #[test]
    fn real_records_focus_entry_and_legacy_hover_keep_the_original_motion_rule() {
        let backing = (640, 400);
        let desired = Some((1916, 1022));
        let last = (200, 111);
        let next = (165, 71);
        // A client may keep its old size: actual motion and new-target entry
        // remain live, and have the same dedup rule as before.
        assert!(forward_pointer_move(last, next, false, desired, backing, || {
            panic!("only a same-target stationary pass checks negotiation")
        }));
        assert!(!forward_pointer_move(next, next, false, desired, backing, || true));
        assert!(forward_pointer_move(last, next, true, desired, backing, || false));
        assert!(!forward_pointer_move(next, next, true, desired, backing, || false));
    }

    #[test]
    fn batch_preserves_each_edge_wheel_direction_and_loss_record() {
        let expected = [
            (1, 0, false),
            (0, 0, false),
            (0, 1, false),
            (0, -1, false),
            (1, 0, true),
            (0, 0, false),
        ];
        let mut q = VecDeque::from(expected);
        let mut b = InputBatch::new();
        let mut got = Vec::new();
        while let Some(sample) = b.next(|| Ok::<_, ()>(q.pop_front())).unwrap() {
            match sample {
                PointerSample::Queued(e) => got.push(e),
                PointerSample::Stationary => panic!("no synthetic pass after queued records"),
            }
        }
        assert_eq!(got, expected);
    }
    #[test]
    fn cap_defers_next_record_without_consuming_it() {
        let mut q: VecDeque<_> = (0..INPUT_BATCH_LIMIT + 1).collect();
        let mut b = InputBatch::new();
        let mut got = 0;
        while b.next(|| Ok::<_, ()>(q.pop_front())).unwrap().is_some() {
            got += 1;
        }
        assert_eq!(got, INPUT_BATCH_LIMIT);
        assert_eq!(q.pop_front(), Some(INPUT_BATCH_LIMIT));
    }
    #[test]
    fn idle_gets_one_stationary_pass_and_errors_are_visible() {
        let mut b = InputBatch::new();
        assert_eq!(
            b.next(|| Ok::<Option<()>, ()>(None)),
            Ok(Some(PointerSample::Stationary))
        );
        assert_eq!(
            b.next(|| panic!("must not poll again")),
            Ok::<Option<PointerSample<()>>, ()>(None)
        );
        let mut b = InputBatch::new();
        assert_eq!(b.next(|| Err::<Option<()>, _>(-5)), Err(-5));
    }
}
