//! Wait on the private installer response only after the busy frame is drawn.
//! A destructive apply is never reissued; any lost send/receive is uncertain.
pub(crate) enum Poll<R> {
    Pending,
    Reply(R),
    Lost,
}

/// Called after the busy view has been successfully presented. No window
/// protocol callback is allowed during the synchronous installer operation.
/// The existing private endpoint controls completion, and there is no resend.
pub(crate) fn once<R>(
    mut before_deadline: impl FnMut() -> bool,
    send: impl FnOnce() -> bool,
    mut receive: impl FnMut() -> Poll<R>,
    mut pause: impl FnMut() -> bool,
) -> Option<R> {
    if !before_deadline() || !send() {
        return None;
    }
    loop {
        if !before_deadline() {
            return None;
        }
        match receive() {
            Poll::Reply(reply) => return Some(reply),
            Poll::Lost => return None,
            Poll::Pending => {
                if !pause() {
                    return None;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    #[test]
    fn one_send_then_pending_replies_no_window_poll() {
        let actions = RefCell::new(vec!["busy-frame-presented"]);
        let polls = Cell::new(0);
        let result = once(
            || true,
            || { actions.borrow_mut().push("apply"); true },
            || {
                actions.borrow_mut().push("receive");
                let n = polls.get();
                polls.set(n + 1);
                if n < 2 { Poll::Pending } else { Poll::Reply(47) }
            },
            || { actions.borrow_mut().push("pause"); true },
        );
        assert_eq!(result, Some(47));
        assert_eq!(*actions.borrow(), [
            "busy-frame-presented", "apply", "receive", "pause", "receive",
            "pause", "receive",
        ]);
    }

    #[test]
    fn failed_send_never_retries_or_reads() {
        let sends = Cell::new(0);
        let result = once::<u32>(
            || true,
            || { sends.set(sends.get() + 1); false },
            || panic!("receive after failed apply"),
            || panic!("pause after failed apply"),
        );
        assert_eq!(result, None);
        assert_eq!(sends.get(), 1);
    }

    #[test]
    fn lost_response_cannot_be_success_or_resend() {
        let sends = Cell::new(0);
        let result = once::<u32>(
            || true,
            || { sends.set(sends.get() + 1); true },
            || Poll::Lost,
            || panic!("pause after loss"),
        );
        assert_eq!(result, None);
        assert_eq!(sends.get(), 1);
    }

    #[test]
    fn failed_wait_is_uncertain_without_retry() {
        let actions = RefCell::new(Vec::new());
        let result = once::<u32>(
            || true,
            || { actions.borrow_mut().push("apply"); true },
            || { actions.borrow_mut().push("receive"); Poll::Pending },
            || { actions.borrow_mut().push("pause"); false },
        );
        assert_eq!(result, None);
        assert_eq!(*actions.borrow(), ["apply", "receive", "pause"]);
    }

    #[test]
    fn expired_or_unavailable_clock_prevents_apply_send() {
        let result = once::<u32>(
            || false,
            || panic!("send without a valid deadline"),
            || panic!("receive without a valid deadline"),
            || panic!("pause without a valid deadline"),
        );
        assert_eq!(result, None);
    }

    #[test]
    fn repeated_pending_expires_absolute_deadline_with_one_send() {
        let elapsed = Cell::new(0);
        let sends = Cell::new(0);
        let reads = Cell::new(0);
        let result = once::<u32>(
            || elapsed.get() < 3,
            || { sends.set(sends.get() + 1); true },
            || { reads.set(reads.get() + 1); Poll::Pending },
            || { elapsed.set(elapsed.get() + 1); true },
        );
        assert_eq!(result, None);
        assert_eq!(sends.get(), 1);
        assert_eq!(reads.get(), 3);
        assert_eq!(elapsed.get(), 3);
    }

    #[test]
    fn immediate_reply_is_not_delayed() {
        assert_eq!(once(|| true, || true, || Poll::Reply(123), || panic!("extra wait")), Some(123));
    }
}
