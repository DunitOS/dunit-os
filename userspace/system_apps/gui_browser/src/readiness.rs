//! Release viewer startup presentation, independent of network authority.
pub const CATALOG: &str = "/system/boot-services/browser-netd.toml";
const OPEN_URL: &str = "--open-url=";

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Readiness {
    NotIncluded,
    NotReady,
    Unknown,
    EndpointPublished,
}

impl Readiness {
    pub fn message(self) -> &'static str {
        match self {
            Self::NotIncluded => "HTTPS service not included in this image.",
            Self::NotReady => "HTTPS service is not ready. Try Fetch again.",
            Self::Unknown => "HTTPS service status is unavailable.",
            Self::EndpointPublished => "Enter an HTTPS address, then choose Fetch.",
        }
    }

    pub fn launch_label(self) -> &'static str {
        match self {
            Self::NotIncluded => "catalog-absent",
            Self::NotReady => "endpoint-absent",
            Self::Unknown => "unavailable",
            Self::EndpointPublished => "endpoint-published",
        }
    }

    // Publication only means it is reasonable to try the IPC client, not that
    // DNS or HTTPS works. An explicitly requested startup fetch (used by the
    // developer image) may wait for a configured service as it did before.
    pub fn can_fetch(self, explicit_startup: bool) -> bool {
        matches!(self, Self::EndpointPublished) || (explicit_startup && matches!(self, Self::NotReady))
    }
}

pub fn initial_url(args: &[impl AsRef<str>]) -> Option<&str> {
    let [argument] = args else { return None };
    let url = argument.as_ref().strip_prefix(OPEN_URL)?;
    let address = url.strip_prefix("https://")?;
    // This is a startup input bound, not a URL/policy parser. The broker still
    // validates requests. Ordinary packaged launches pass no such argument.
    (!address.is_empty()
        && url.len() <= 2048
        && url.bytes().all(|byte| matches!(byte, 0x21..=0x7e)))
        .then_some(url)
}

/// Failures of the local parent/child channel, not replies from browser_netd.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PipeFailure {
    Closed,
    Send,
    Receive,
    InvalidFrame,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BridgeFailure {
    Unavailable,
    Transport(PipeFailure),
}

impl BridgeFailure {
    pub fn message(self) -> &'static str {
        match self {
            Self::Unavailable => "HTTPS service is unavailable. Try Fetch again.",
            Self::Transport(PipeFailure::Closed) =>
                "HTTPS service bridge closed. Try Fetch again.",
            Self::Transport(PipeFailure::Send) =>
                "Could not send to the HTTPS service bridge. Try Fetch again.",
            Self::Transport(PipeFailure::Receive) =>
                "Could not read from the HTTPS service bridge. Try Fetch again.",
            Self::Transport(PipeFailure::InvalidFrame) =>
                "HTTPS service bridge returned an invalid frame. Try Fetch again.",
        }
    }
}

/// One explicit request. A broken or desynchronized pipe cannot be reused,
/// but never replay through a new bridge on this request. A complete reply
/// (including a broker rejection) leaves the transport untouched.
pub fn fetch_once<Bridge, Reply>(
    bridge: &mut Option<Bridge>,
    start: impl FnOnce() -> Option<Bridge>,
    request: impl FnOnce(&Bridge) -> Result<Reply, PipeFailure>,
) -> Result<Reply, BridgeFailure> {
    if bridge.is_none() {
        *bridge = start();
    }
    let reply = request(bridge.as_ref().ok_or(BridgeFailure::Unavailable)?);
    if reply.is_err() {
        *bridge = None;
    }
    reply.map_err(BridgeFailure::Transport)
}

#[cfg(test)]
mod tests {
    use super::{fetch_once, initial_url, BridgeFailure, PipeFailure, Readiness};
    use std::cell::Cell;
    #[test]
    fn only_a_single_explicit_https_argument_requests_a_startup_fetch() {
        let fixture = "--open-url=https://https.du.net.test/viewer";
        assert_eq!(initial_url(&[fixture]), Some("https://https.du.net.test/viewer"));
        for args in [
            &[][..], &["https://https.du.net.test/viewer"], &[fixture, "extra"],
            &["--open-url=http://example.test/"], &["--open-url=https://"],
            &["--open-url=https://one.test/a b"], &["--open-url=https://one.test/\n"],
        ] {
            assert_eq!(initial_url(args), None);
        }
        let oversized = format!("--open-url=https://one.test/{}", "a".repeat(2048));
        assert_eq!(initial_url(&[&oversized]), None);
    }

    #[test]
    fn only_a_new_fetch_reopens_a_failed_pipe_and_broker_replies_reuse_it() {
        struct Bridge<'a>(&'a Cell<usize>);
        impl Drop for Bridge<'_> {
            fn drop(&mut self) {
                self.0.set(self.0.get() + 1);
            }
        }

        let starts = Cell::new(0);
        let drops = Cell::new(0);
        let requests = Cell::new(0);
        let start = || {
            starts.set(starts.get() + 1);
            Some(Bridge(&drops))
        };
        let mut bridge = None;
        for (i, failure) in [
            PipeFailure::Closed, PipeFailure::Send, PipeFailure::Receive, PipeFailure::InvalidFrame,
        ].into_iter().enumerate() {
            let opened = fetch_once(&mut bridge, start, |_| Ok(200));
            assert_eq!(opened, Ok(200));
            assert_eq!(starts.get(), i + 1);
            for denied in ["HTTP 403", "authentication failed", "blocked by policy"] {
                let rejected = fetch_once(&mut bridge, start, |_| Ok(Err::<u16, _>(denied)));
                assert_eq!(rejected, Ok(Err(denied)));
                assert_eq!(starts.get(), i + 1);
                assert_eq!(drops.get(), i);
            }
            let err = BridgeFailure::Transport(failure);
            assert_eq!(fetch_once(&mut bridge, start, |_| {
                requests.set(requests.get() + 1);
                Err::<(), _>(failure)
            }), Err(err));
            assert_eq!(requests.get(), i + 1);
            assert_eq!(starts.get(), i + 1);
            assert_eq!(drops.get(), i + 1);
            assert!(bridge.is_none());
            assert!(!err.message().contains("timed out"));
        }
        assert_eq!(
            fetch_once(&mut bridge, || None, |_| -> Result<(), _> { panic!("no pipe opened") }),
            Err(BridgeFailure::Unavailable)
        );
        assert!(bridge.is_none());
    }

    #[test]
    fn no_catalog_or_unknown_state_can_never_start_the_transport() {
        for state in [Readiness::NotIncluded, Readiness::Unknown] {
            assert!(!state.can_fetch(false));
            assert!(!state.can_fetch(true));
        }
        assert!(!Readiness::NotReady.can_fetch(false));
        assert!(Readiness::NotReady.can_fetch(true));
        assert!(Readiness::EndpointPublished.can_fetch(false));
        assert!(Readiness::EndpointPublished.can_fetch(true));
        assert_eq!(Readiness::NotIncluded.message(), "HTTPS service not included in this image.");
        assert_eq!(Readiness::NotIncluded.launch_label(), "catalog-absent");
        assert_ne!(Readiness::Unknown.message(), Readiness::NotReady.message());
        assert!(!Readiness::EndpointPublished.message().contains("connected"));
    }
}
