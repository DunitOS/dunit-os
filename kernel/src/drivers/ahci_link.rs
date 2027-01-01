//! Bounded SATA link observation during AHCI discovery.
//! The caller owns a reset, mapped and stopped port; this module reads only
//! PxSSTS and does not change PHY power, reset, DMA or interrupt ownership.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Outcome {
    Ready,
    Absent,
    TimedOut,
    Offline,
    Invalid,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Probe {
    pub(super) outcome: Outcome,
    pub(super) status: u32,
}

/// Poll budgets are positive and absence_polls <= total_polls. They bound
/// I/O before the kernel clock is available, not an asserted wall-clock delay.
pub(super) fn poll(
    mut read_status: impl FnMut() -> u32,
    absence_polls: usize,
    total_polls: usize,
) -> Probe {
    let mut last = 0;
    let mut saw_device = false;
    for attempt in 0..total_polls {
        last = read_status();
        let det = last & 0x0f;
        let ipm = (last >> 8) & 0x0f;
        let done = match det {
            _ if last == u32::MAX => Some(Outcome::Invalid),
            // DET=0: no device detected. Allow an initially empty observation
            // to settle after power/spin-up without stalling on empty ports.
            0 if !saw_device && attempt + 1 >= absence_polls => Some(Outcome::Absent),
            0 => None,
            // DET=1: a device is detected but PHY communication is not
            // established; retain the full budget even if the link flaps.
            1 => { saw_device = true; None }
            3 if ipm == 1 => Some(Outcome::Ready),
            // A present but not-yet-active PHY may settle into active.
            // Valid non-active IPM codes are 0, Partial(2), Slumber(6),
            // and DevSleep(8). No active wake transition is requested here.
            3 if matches!(ipm, 0 | 2 | 6 | 8) => { saw_device = true; None }
            // DET=4: PHY offline (not a ready disk).
            4 => Some(Outcome::Offline),
            _ => Some(Outcome::Invalid),
        };
        if let Some(outcome) = done {
            return Probe { outcome, status: last };
        }
        core::hint::spin_loop();
    }
    Probe { outcome: Outcome::TimedOut, status: last }
}

#[cfg(test)]
mod tests {
    use super::*;
    const ABSENCE: usize = 3;
    const BUDGET: usize = 10;
    fn observe(sequence: &[u32], fallback: u32) -> (Probe, usize) {
        let mut reads = 0;
        let result = poll(|| {
            let value = sequence.get(reads).copied().unwrap_or(fallback);
            reads += 1;
            value
        }, ABSENCE, BUDGET);
        (result, reads)
    }
    const ACTIVE: u32 = 0x123; // DET=3/IPM=1, with nonzero speed
    #[test]
    fn ready_is_immediate_and_absent_is_short() {
        assert_eq!(observe(&[], ACTIVE), (Probe { outcome: Outcome::Ready, status: ACTIVE }, 1));
        assert_eq!(observe(&[], 0), (Probe { outcome: Outcome::Absent, status: 0 }, ABSENCE));
    }
    #[test]
    fn initial_det_zero_and_delayed_phy_can_reach_active() {
        assert_eq!(observe(&[0, 0, 1, 1, ACTIVE], 0),
            (Probe { outcome: Outcome::Ready, status: ACTIVE }, 5));
    }
    #[test]
    fn pending_device_keeps_full_budget_after_temporary_link_loss() {
        assert_eq!(observe(&[1, 0, 0, 0, 0x603, ACTIVE], 0),
            (Probe { outcome: Outcome::Ready, status: ACTIVE }, 6));
    }
    #[test]
    fn all_valid_nonactive_ipm_states_wait_for_active() {
        for status in [0x003, 0x203, 0x603, 0x803] {
            assert_eq!(observe(&[status, status, status, ACTIVE], 0),
                (Probe { outcome: Outcome::Ready, status: ACTIVE }, 4));
            assert_eq!(observe(&[], status),
                (Probe { outcome: Outcome::TimedOut, status }, BUDGET));
        }
    }
    #[test]
    fn detected_but_unready_links_never_fake_absence_or_success() {
        assert_eq!(observe(&[], 1), (Probe { outcome: Outcome::TimedOut, status: 1 }, BUDGET));
        assert_eq!(observe(&[1], 0), (Probe { outcome: Outcome::TimedOut, status: 0 }, BUDGET));
    }
    #[test]
    fn offline_unmapped_and_reserved_status_fail_without_more_reads() {
        for (status, outcome) in [(4, Outcome::Offline), (u32::MAX, Outcome::Invalid),
                                  (2, Outcome::Invalid), (0x303, Outcome::Invalid)] {
            assert_eq!(observe(&[1, status, ACTIVE], 0),
                (Probe { outcome, status }, 2));
        }
    }
}
