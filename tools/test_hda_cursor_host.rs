//! Run with `rustc --edition=2021 --test tools/test_hda_cursor_host.rs`.
const RATE: usize = 48_000;
const CHANNELS: usize = 2;

#[path = "../kernel/src/drivers/audio/cursor.rs"]
mod cursor;

use cursor::{Cursor, PERIOD, RING};

const MS: u64 = 1_000_000;

#[test]
fn prefers_dma_and_keeps_position_through_single_sample_glitches() {
    let mut cursor = Cursor::new(0);
    assert_eq!(cursor.observe(1922, 1856, 10 * MS), Some(1920));
    assert_eq!(cursor.observe(1916, 1852, 11 * MS), Some(0));
    assert_eq!(cursor.observe(u32::MAX as usize, 1824, 12 * MS), Some(0));
    assert_eq!(cursor.observe(0, 0, 13 * MS), Some(0));
    assert_eq!(cursor.observe(3840, 3752, 20 * MS), Some(1920));
}

#[test]
fn handles_many_wraps_and_a_sample_at_the_buffer_boundary() {
    let mut cursor = Cursor::new(0);
    for i in 1..=128 {
        let pos = i * PERIOD % RING;
        let dma = if pos == 0 { RING } else { pos };
        assert_eq!(cursor.observe(dma, pos, i as u64 * 22 * MS), Some(PERIOD));
    }
}

#[test]
fn falls_back_to_link_position_when_dma_position_is_stuck_at_startup() {
    let mut cursor = Cursor::new(0);
    assert_eq!(cursor.observe(0, 1920, 10 * MS), Some(0));
    assert_eq!(cursor.observe(0, 5760, 30 * MS), Some(5760));
    assert_eq!(cursor.observe(3840, 7680, 40 * MS), Some(1920));
}

#[test]
fn stale_samples_cannot_extend_the_observation_deadline() {
    let mut cursor = Cursor::new(0);
    assert_eq!(cursor.observe(1920, 1920, 10 * MS), Some(1920));
    assert_eq!(cursor.observe(1920, 1920, 550 * MS), Some(0));
    assert_eq!(cursor.observe(1920, 1920, 700 * MS), None);
}
