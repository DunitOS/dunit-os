//! The unprivileged archive-console session. No managed storage capability,
//! generic service discovery, writable requests that confer authority, or
//! display/input access. Only the existing immutable network contracts apply.
use super::{package_fetch, live_package_fetch::LiveFetch, Service, RunState, RestartPolicy};
use dunit::{fs, process::{self, Child}, time::{self, Duration}};
use libdunit as d;

pub(super) const ARG: &str = "--live-terminal-v1";
const NETD_MANIFEST: &str = "/system/boot-services/netd.toml";
const NETD_POLICY: &[u8] = include_bytes!("../../../../services/boot/netd.toml");
const MAX_SHELL_RESTARTS: usize = 2;

enum Fetch {
    Eager(package_fetch::Fetcher),
    OnRequest(LiveFetch),
}
impl Fetch {
    fn tick(&mut self, root: u32) {
        match self {
            Self::Eager(fetch) => fetch.tick(Some(root)),
            Self::OnRequest(fetch) => fetch.tick(Some(root)),
        }
    }
    fn shutdown(&mut self) -> Result<(), &'static str> {
        match self {
            Self::Eager(fetch) => fetch.shutdown(),
            Self::OnRequest(fetch) => fetch.shutdown(),
        }
    }
}
struct Network {
    root: u32,
    netd: Service,
    fetcher: Option<Fetch>,
}
impl Network {
    fn open(root: u32) -> Result<Self, &'static str> {
        let raw = fs::read_bounded(NETD_MANIFEST, 1024).map_err(|_| "missing netd policy")?;
        if raw.as_slice() != NETD_POLICY { return Err("unsupported netd policy") }
        let netd = super::parse_service(core::str::from_utf8(NETD_POLICY).map_err(|_| "invalid netd policy")?, true)
            .ok_or("invalid netd manifest")?;
        if netd.name != "netd" || netd.exec != "/system/libexec/netd" ||
            netd.net_devices.as_slice() != [0] || !netd.net_service ||
            netd.net_connect.is_some() || netd.fallback.is_some() ||
            netd.policy != RestartPolicy::OnFailure || netd.max_restarts == 0 || netd.max_restarts > 5 {
            return Err("invalid netd scope")
        }
        let request = LiveFetch::open_on_request()?;
        let fetcher = match fs::read_bounded(package_fetch::MANIFEST, 1024) {
            Err(e) if e.raw_os_error() == d::ENOENT => request.map(Fetch::OnRequest),
            Ok(_) if request.is_some() => return Err("ambiguous Live fetch policies"),
            Ok(raw) if raw.as_slice() == package_fetch::POLICY => {
                let svc = super::parse_service(core::str::from_utf8(&raw).map_err(|_| "invalid fetch policy")?, true)
                    .ok_or("invalid fetch manifest")?;
                Some(Fetch::Eager(package_fetch::Fetcher::from_service(svc, true)?))
            }
            _ => return Err("unsupported fetch policy"),
        };
        Ok(Self { root, netd, fetcher })
    }
    fn tick(&mut self) {
        super::step_with_root(&mut self.netd, Some(self.root));
        if let Some(fetcher) = &mut self.fetcher { fetcher.tick(self.root); }
    }
    fn shutdown(&mut self) -> Result<(), &'static str> {
        // Retire both workers even if one outcome is uncertain; never reissue
        // a fetch grant or resume the shell after uncertain shutdown.
        let fetch_result = self.fetcher.as_mut().map_or(Ok(()), Fetch::shutdown);
        let net_result = if let RunState::Running(ref mut child) = self.netd.state {
            child.terminate_and_wait().map(|_| ()).map_err(|_| "netd retirement failed")
        } else { Ok(()) };
        if net_result.is_ok() { self.netd.state = RunState::Stopped; }
        fetch_result.and(net_result)
    }
}

pub(super) fn run() -> ! {
    if d::argc() != 2 || d::arg(0) != Some("init") {
        super::log("live-terminal: invalid arguments");
        process::exit(2)
    }
    // A forged argv or environment provides no owner-bound root handle.
    let root = dunit::env::var("DUNIT_NET_ROOT").ok().flatten().as_deref()
        .and_then(super::parse_u32).filter(|h| *h != 0);
    let Some(root) = root.filter(|h| d::handle_rights(*h) == d::RIGHT_NET_CONTROL as isize) else {
        super::log("live-terminal: scoped root unavailable; refusing supervisor");
        process::exit(2)
    };
    let mut network = match Network::open(root) {
        Ok(network) => Some(network),
        Err(error) => {
            let _ = d::handle_close(root);
            super::log(error);
            None
        }
    };
    super::log("live-terminal: ordinary shell; volatile packages only");
    let mut outcome = 1;
    for restart in 0..=MAX_SHELL_RESTARTS {
        // Explicit removal of the bootstrap number; process handles are never
        // inherited into this ordinary child. A terminal grant is not a net grant.
        let mut shell = match Child::spawn_with_env("/app/dsh", &["dsh"], &["DUNIT_NET_ROOT="]) {
            Ok(child) => child,
            Err(_) => {
                super::log("live-terminal: shell launch failed");
                break
            }
        };
        super::log("live-terminal: shell ready");
        loop {
            if let Some(network) = &mut network { network.tick(); }
            match shell.try_wait() {
                Ok(Some(status)) => {
                    if status.success() { outcome = 0; }
                    break
                }
                Ok(None) => {}
                Err(_) => {
                    super::log("live-terminal: shell wait failed");
                    if shell.terminate_and_wait().is_err() { restart_failed(network, root); }
                    break
                }
            }
            let _ = time::sleep(Duration::from_millis(10));
        }
        if outcome == 0 || restart == MAX_SHELL_RESTARTS { break }
        super::log("live-terminal: shell restart");
    }
    if let Some(ref mut network) = network {
        if let Err(error) = network.shutdown() {
            super::log(error);
            outcome = 3;
        }
        let _ = d::handle_close(root);
    }
    super::log("live-terminal: stopped");
    process::exit(outcome)
}

fn restart_failed(mut network: Option<Network>, root: u32) -> ! {
    if let Some(network) = &mut network {
        let _ = network.shutdown();
        let _ = d::handle_close(root);
    }
    super::log("live-terminal: uncertain shell retirement; stopping");
    process::exit(3)
}
