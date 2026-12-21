//! One explicit test request per private channel; used verbatim by host tests.

pub const FETCH: u8 = 1;
pub const UNAVAILABLE: u8 = 2;
pub const FAILED: u8 = 3;
pub const BODY: u8 = 4;
pub const MAX_BODY: usize = 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome<B> {
    Closed,
    Invalid,
    Unavailable,
    Failed,
    Body(B),
}

/// EOF with no input is a clean close. EOF after one Fetch admits one operation.
/// Both closures are single-use: no implicit retry or reopen on failure.
pub fn run<T, B>(
    request: &[u8],
    load_trust: impl FnOnce() -> Option<T>,
    get_once: impl FnOnce(T) -> Result<B, ()>,
) -> Outcome<B> {
    match request {
        [] => Outcome::Closed,
        [FETCH] => match load_trust() {
            None => Outcome::Unavailable,
            Some(trust) => match get_once(trust) {
                Ok(body) => Outcome::Body(body),
                Err(()) => Outcome::Failed,
            },
        },
        _ => Outcome::Invalid,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn closing_an_unused_channel_never_reads_trust_or_opens_transport() {
        assert_eq!(
            run::<(), ()>(&[], || panic!(), |_| panic!()),
            Outcome::Closed
        );
    }

    #[test]
    fn a_request_is_admitted_once_only_after_its_own_channel_closes() {
        let calls = Cell::new(0);
        let got = run(
            &[FETCH],
            || Some(42),
            |trust| {
                assert_eq!(trust, 42);
                calls.set(calls.get() + 1);
                Ok(b"first reply")
            },
        );
        assert_eq!(got, Outcome::Body(b"first reply"));
        assert_eq!(calls.get(), 1);
        assert_eq!(
            run::<(), ()>(&[FETCH, FETCH], || panic!(), |_| panic!()),
            Outcome::Invalid
        );
    }

    #[test]
    fn missing_trust_never_calls_transport() {
        assert_eq!(
            run::<(), ()>(&[FETCH], || None, |_| panic!()),
            Outcome::Unavailable
        );
    }

    #[test]
    fn failed_transport_is_not_replayed_and_does_not_bind_the_next_channel() {
        let calls = Cell::new(0);
        let fail = run::<(), &[u8]>(
            &[FETCH],
            || Some(()),
            |_| {
                calls.set(calls.get() + 1);
                Err(())
            },
        );
        assert_eq!(fail, Outcome::Failed);
        assert_eq!(calls.get(), 1);
        assert_eq!(
            run(&[FETCH], || Some(()), |_| Ok(b"new explicit reply")),
            Outcome::Body(b"new explicit reply")
        );
        assert_eq!(calls.get(), 1);
    }
}
