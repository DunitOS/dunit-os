//! Compact Installed DWM boot lease. Never populated through spawn or a syscall.
use core::sync::atomic::{AtomicU64, Ordering};

pub(crate) enum SeatUse {
    Acquire,
    OwnedBy(u64),
}

pub(super) struct SeatSlot(AtomicU64);

impl SeatSlot {
    pub(super) const fn new() -> Self {
        Self(AtomicU64::new(0))
    }

    pub(super) fn bind(&self, pid: u64) -> Option<BoundSeat<'_>> {
        (pid != 0 && self.0.compare_exchange(0, pid, Ordering::AcqRel, Ordering::Acquire).is_ok())
            .then_some(()).map(|()| BoundSeat { slot: self, pid })
    }

    pub(super) fn allows(&self, pid: Option<u64>, use_kind: SeatUse) -> bool {
        let eligible = self.0.load(Ordering::Acquire);
        eligible != 0 && pid == Some(eligible) && match use_kind {
            SeatUse::Acquire => true,
            SeatUse::OwnedBy(owner) => owner == eligible,
        }
    }
}

pub(super) struct BoundSeat<'a> {
    slot: &'a SeatSlot,
    pid: u64,
}

impl Drop for BoundSeat<'_> {
    fn drop(&mut self) {
        let _ = self.slot.0.compare_exchange(self.pid, 0, Ordering::AcqRel, Ordering::Acquire);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_bound_process_may_acquire_and_only_current_owner_may_use() {
        let seat = SeatSlot::new();
        assert!(seat.bind(0).is_none());
        assert!(!seat.allows(Some(0), SeatUse::Acquire));
        assert!(!seat.allows(Some(19), SeatUse::Acquire));
        let binding = seat.bind(19).unwrap();
        assert!(seat.bind(21).is_none());
        assert!(seat.allows(Some(19), SeatUse::Acquire));
        assert!(!seat.allows(Some(20), SeatUse::Acquire));
        assert!(!seat.allows(None, SeatUse::Acquire));
        assert!(!seat.allows(Some(19), SeatUse::OwnedBy(0)));
        assert!(!seat.allows(Some(19), SeatUse::OwnedBy(20)));
        assert!(!seat.allows(Some(20), SeatUse::OwnedBy(19)));
        assert!(seat.allows(Some(19), SeatUse::OwnedBy(19)));
        drop(binding);
        assert!(!seat.allows(Some(19), SeatUse::OwnedBy(19)));
        assert!(seat.bind(21).is_some());
    }
}
