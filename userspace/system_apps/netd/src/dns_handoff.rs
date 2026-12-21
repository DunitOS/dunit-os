//! Disposition of active or buffered DNS work at an applied context change.
use dunit::errno;
use dunit_net_core::router::DnsContext;

#[derive(Clone, Copy)]
pub(super) struct DnsHandoff {
    active: Option<u64>,
    has_servers: bool,
}

impl DnsHandoff {
    pub(super) fn observe(
        current: &mut DnsContext,
        next: DnsContext,
        active: Option<u64>,
    ) -> Option<Self> {
        if *current == next {
            return None;
        }
        // Compare successive applied views, not a transaction's initial view:
        // A -> B -> A and a temporary withdrawal are each separate handoffs.
        let has_servers = next.has_servers();
        *current = next;
        Some(Self { active, has_servers })
    }

    pub(super) fn affects(self, token: u64, pending_reply: bool) -> bool {
        self.active == Some(token) || pending_reply
    }

    pub(super) fn error(self, v4_revoked: bool) -> isize {
        if !self.has_servers && v4_revoked {
            // Keep the existing result of a new lookup after full withdrawal.
            errno::EPIPE
        } else {
            errno::EAGAIN
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dunit_net_core::router::{InterfaceView, MultiRouter};

    fn context(last: u8) -> DnsContext {
        let mut router = MultiRouter::new();
        let mut nic = InterfaceView::empty(0, 10);
        nic.ipv4 = Some(([192, 0, 2, 2], [255, 255, 255, 0]));
        nic.ipv4_dns.push([192, 0, 2, last]);
        router.set_interface(nic);
        router.dns_context()
    }

    #[test]
    fn dns_handoff_observes_each_applied_change_including_aba() {
        let mut current = context(53);
        assert!(DnsHandoff::observe(&mut current, context(53), Some(41)).is_none());
        let b = DnsHandoff::observe(&mut current, context(54), Some(41)).unwrap();
        assert!(b.affects(41, false));
        assert_eq!(b.error(false), errno::EAGAIN);
        assert!(DnsHandoff::observe(&mut current, context(53), None).is_some());
        assert!(DnsHandoff::observe(&mut current, DnsContext::default(), Some(42)).is_some());
        assert!(DnsHandoff::observe(&mut current, context(53), None).is_some());
    }

    #[test]
    fn dns_handoff_matches_only_active_or_buffered_dns_work() {
        let handoff = DnsHandoff { active: Some(41), has_servers: true };
        assert!(handoff.affects(41, false));
        assert!(handoff.affects(42, true));
        assert!(!handoff.affects(42, false));
        assert!(!DnsHandoff { active: None, has_servers: true }.affects(41, false));
    }

    #[test]
    fn dns_handoff_keeps_full_withdrawal_error() {
        for (has_servers, revoked, error) in [
            (false, true, errno::EPIPE),
            (false, false, errno::EAGAIN),
            (true, false, errno::EAGAIN),
            (true, true, errno::EAGAIN),
        ] {
            assert_eq!(DnsHandoff { active: Some(41), has_servers }.error(revoked), error);
        }
    }
}
