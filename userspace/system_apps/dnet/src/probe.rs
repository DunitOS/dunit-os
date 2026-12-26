//! A single specified TCP endpoint diagnostic. The first resolved address is
//! explicit in the report; no address/port sweep, retry or application payload.
use core::fmt;
use dunit::{
    errno, io::Write,
    net::{resolve_addrs_timeout, IpAddr, NetGrant, SocketAddr, TcpStream},
    time::{Duration, Instant},
    Error,
};

const DEFAULT_MS: u64 = 10_000;
const MIN_MS: u64 = 100;
const MAX_MS: u64 = 30_000;
const USAGE: &str = "usage: dnet probe HOST PORT [--timeout-ms 100..30000]";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target<'a> {
    Literal(IpAddr),
    Name(&'a str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Options<'a> {
    target: Target<'a>,
    port: u16,
    timeout_ms: u64,
}

fn hostname(text: &str) -> bool {
    let name = text.strip_suffix('.').unwrap_or(text);
    !name.is_empty() && text.len() <= 253 && !name.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        && name.split('.').all(|label| {
            !label.is_empty() && label.len() <= 63 && !label.starts_with('-')
                && !label.ends_with('-') && label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

impl<'a> Options<'a> {
    fn parse(args: &[&'a str]) -> core::result::Result<Self, &'static str> {
        let (host, port, timeout_ms) = match args {
            [host, port] => (*host, *port, DEFAULT_MS),
            [host, port, "--timeout-ms", timeout] => {
                let ms = timeout.parse::<u64>().ok()
                    .filter(|_| timeout.bytes().all(|b| b.is_ascii_digit()))
                    .filter(|ms| (MIN_MS..=MAX_MS).contains(ms)).ok_or("invalid timeout; use 100..30000 milliseconds")?;
                (*host, *port, ms)
            }
            _ => return Err(USAGE),
        };
        let port = port.parse::<u16>().ok().filter(|_| port.bytes().all(|b| b.is_ascii_digit())).filter(|n| *n != 0)
            .ok_or("invalid TCP port; use one number from 1 to 65535")?;
        // Brackets are conventional for IPv6 literals; scope-zone syntax is
        // deliberately not invented here (current command takes a host only).
        let target = if let Some(ip) = host.strip_prefix('[').and_then(|v| v.strip_suffix(']')) {
            match ip.parse::<IpAddr>() {
                Ok(v @ IpAddr::V6(_)) => Target::Literal(v),
                _ => return Err("invalid bracketed IPv6 address"),
            }
        } else if let Ok(ip) = host.parse::<IpAddr>() {
            Target::Literal(ip)
        } else if hostname(host) {
            Target::Name(host)
        } else {
            return Err("invalid host; use a DNS name or one IPv4/IPv6 address (not a URL or range)");
        };
        Ok(Self { target, port, timeout_ms })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage { Grant, Dns, Tcp, Local }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Failure {
    stage: Stage,
    error: Error,
}

impl Failure {
    fn new(stage: Stage, error: Error) -> Self { Self { stage, error } }
    fn code(self) -> i32 {
        match self.stage { Stage::Grant => 3, Stage::Dns => 4, Stage::Tcp => 5, Stage::Local => 1 }
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let stage = match self.stage { Stage::Grant => "grant", Stage::Dns => "DNS", Stage::Tcp => "TCP", Stage::Local => "local" };
        let message = match (self.stage, self.error.0) {
            (Stage::Local, _) => "local clock or output unavailable",
            (_, errno::EACCES | errno::EPERM) => "network permission denied; use an existing scoped NET_CONNECT grant",
            (_, errno::EAGAIN) => "deadline expired or operation not ready",
            (Stage::Dns, errno::ENOENT) => "no address returned for this name; check DNS name and configuration",
            (Stage::Dns, errno::EPIPE) => "network service unavailable or closed; check netd and nmcli diagnose",
            (Stage::Tcp, errno::EPIPE) => "connection or network service closed; check the specified service and netd",
            (Stage::Dns, _) => "DNS lookup failed; check link/IP/DNS configuration with nmcli diagnose",
            (Stage::Tcp, _) => "connection failed; check selected address, port and network status",
            (Stage::Grant, _) => "cannot obtain existing network grant; check authorized launch and netd",
        };
        write!(f, "{stage}: {message} ({})", self.error)
    }
}

struct Budget { started: Instant, deadline: Instant }
impl Budget {
    fn new(ms: u64) -> core::result::Result<Self, Failure> {
        let started = Instant::now().map_err(|e| Failure::new(Stage::Local, e))?;
        let deadline = started.checked_add(Duration::from_millis(ms))
            .ok_or(Failure::new(Stage::Local, Error(errno::EINVAL)))?;
        Ok(Self { started, deadline })
    }
    fn remaining(&self, stage: Stage) -> core::result::Result<Duration, Failure> {
        let now = Instant::now().map_err(|e| Failure::new(Stage::Local, e))?;
        let remaining = self.deadline.saturating_duration_since(now);
        if remaining.is_zero() { return Err(Failure::new(stage, Error(errno::EAGAIN))); }
        Ok(remaining)
    }
}

fn elapsed(started: Instant) -> core::result::Result<u128, Failure> {
    started.elapsed().map(|d| d.as_millis()).map_err(|e| Failure::new(Stage::Local, e))
}

fn show(out: &mut impl Write, args: fmt::Arguments<'_>) -> core::result::Result<(), Failure> {
    // These are bounded one-line messages (host name <=253 bytes). Format
    // before native I/O so one logical diagnostic isn't fragmented into
    // several serial/console records by each substituted argument.
    let line = alloc::fmt::format(args);
    out.write_all(line.as_bytes()).map_err(|e| Failure::new(Stage::Local, e))
}

fn probe_with_grant(options: Options<'_>, grant: &NetGrant, budget: Budget, out: &mut impl Write)
    -> core::result::Result<(), Failure>
{
    let target = match options.target {
        Target::Literal(ip) => {
            show(out, format_args!("dnet probe: DNS skipped (literal={ip})\n"))?;
            ip
        }
        Target::Name(host) => {
            let start = Instant::now().map_err(|e| Failure::new(Stage::Local, e))?;
            let addresses = resolve_addrs_timeout(grant, host, budget.remaining(Stage::Dns)?)
                .map_err(|e| Failure::new(Stage::Dns, e))?;
            let _ = budget.remaining(Stage::Dns)?;
            let selected = *addresses.first().ok_or(Failure::new(Stage::Dns, Error(errno::ENOENT)))?;
            show(out, format_args!("dnet probe: DNS {host} -> {selected} ({} address(es); first only; {} ms)\n",
                addresses.len(), elapsed(start)?))?;
            selected
        }
    };
    let endpoint = SocketAddr::new(target, options.port);
    show(out, format_args!("dnet probe: TCP checking {endpoint}\n"))?;
    let start = Instant::now().map_err(|e| Failure::new(Stage::Local, e))?;
    let stream = TcpStream::connect_timeout(grant, endpoint, budget.remaining(Stage::Tcp)?)
        .map_err(|e| Failure::new(Stage::Tcp, e))?;
    // Check the typed IPv4/IPv6 peer, never claim a different endpoint.
    let peer = stream.peer_socket_addr().map_err(|e| Failure::new(Stage::Tcp, e))?;
    if peer.ip() != endpoint.ip() || peer.port() != endpoint.port() {
        return Err(Failure::new(Stage::Tcp, Error(errno::EIO)));
    }
    let _ = budget.remaining(Stage::Tcp)?;
    drop(stream);
    show(out, format_args!("dnet probe: TCP connected {peer} ({} ms; total {} ms; TCP only)\n",
        elapsed(start)?, elapsed(budget.started)?))
}

fn finish(result: core::result::Result<(), Failure>, err: &mut impl Write) -> i32 {
    match result {
        Ok(()) => 0,
        Err(failure) => {
            let _ = show(err, format_args!("dnet probe: {failure}\n"));
            failure.code()
        }
    }
}

fn parsed<'a>(args: &[&'a str], err: &mut impl Write) -> core::result::Result<Options<'a>, i32> {
    Options::parse(args).map_err(|message| {
        let _ = show(err, format_args!("dnet probe: {message}\n"));
        2
    })
}

pub fn command(args: &[&str], out: &mut impl Write, err: &mut impl Write) -> i32 {
    let options = match parsed(args, err) { Ok(o) => o, Err(code) => return code };
    let result = (|| {
        let budget = Budget::new(options.timeout_ms)?;
        let grant = super::acquire_grant_until(budget.deadline).map_err(|e| Failure::new(Stage::Grant, e))?;
        let _ = budget.remaining(Stage::Grant)?;
        probe_with_grant(options, &grant, budget, out)
    })();
    finish(result, err)
}

// The opt-in guest fixture drives the identical parser, deadline, diagnostic
// output and networking function using its already-owned real NetGrant. No
// test-only authority or endpoint bypass enters the ordinary command.
#[cfg(feature = "probe-fixture")]
pub fn scoped_command(args: &[&str], grant: &NetGrant, out: &mut impl Write, err: &mut impl Write) -> i32 {
    let options = match parsed(args, err) { Ok(o) => o, Err(code) => return code };
    finish(Budget::new(options.timeout_ms).and_then(|budget| probe_with_grant(options, grant, budget, out)), err)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parser_accepts_one_endpoint_and_strict_budget() {
        let o = Options::parse(&["192.0.2.10", "5432"]).unwrap();
        assert_eq!(o.target, Target::Literal("192.0.2.10".parse().unwrap()));
        assert_eq!((o.port, o.timeout_ms), (5432, DEFAULT_MS));
        let o = Options::parse(&["[2001:db8::1]", "443", "--timeout-ms", "100"]).unwrap();
        assert_eq!(o.target, Target::Literal("2001:db8::1".parse().unwrap()));
        assert_eq!(o.timeout_ms, MIN_MS);
        let o = Options::parse(&["probe.du.net.test", "1", "--timeout-ms", "30000"]).unwrap();
        assert_eq!(o.target, Target::Name("probe.du.net.test"));
        assert_eq!(o.timeout_ms, MAX_MS);
    }
    #[test]
    fn malformed_host_port_budget_and_multiple_endpoints_refused() {
        for host in ["", "https://du.net.test", "192.0.2.0/24", "192.0.2.999", "example..test", "-host", "host-", "*.test", "x\ny", "[192.0.2.1]", "fe80::1%1", "a,b"] {
            assert!(Options::parse(&[host,"443"]).is_err(), "{host:?}");
        }
        for port in ["", "0", "65536", "-1", "+1", "1,2", "1-10"] { assert!(Options::parse(&["du.net.test",port]).is_err()); }
        for timeout in ["", "0", "99", "30001", "-1", "+100", "100ms"] {
            assert!(Options::parse(&["du.net.test","443","--timeout-ms",timeout]).is_err());
        }
        assert!(Options::parse(&["du.net.test","443","another.test","443"]).is_err());
        assert!(Options::parse(&["du.net.test","443","--timeout-ms"]).is_err());
    }
    #[test]
    fn formatted_diagnostics_are_one_native_line() {
        #[derive(Default)]
        struct Sink { writes: usize, bytes: alloc::vec::Vec<u8> }
        impl Write for Sink {
            fn write(&mut self, data: &[u8]) -> dunit::Result<usize> {
                self.writes += 1;
                self.bytes.extend_from_slice(data);
                Ok(data.len())
            }
        }
        let mut out = Sink::default();
        let ip: IpAddr = "192.0.2.10".parse().unwrap();
        show(&mut out, format_args!("dnet probe: TCP connected {} ({} ms)\n", SocketAddr::new(ip, 5432), 9)).unwrap();
        assert_eq!(out.writes, 1);
        assert_eq!(&out.bytes, b"dnet probe: TCP connected 192.0.2.10:5432 (9 ms)\n");
        let mut err = Sink::default();
        assert_eq!(finish(Err(Failure::new(Stage::Tcp, Error(errno::EAGAIN))), &mut err), 5);
        assert_eq!(err.writes, 1);
        assert_eq!(&err.bytes, b"dnet probe: TCP: deadline expired or operation not ready (EAGAIN)\n");
    }
    #[test]
    fn failure_codes_are_stage_specific_without_invented_errno() {
        assert_eq!(Failure::new(Stage::Grant, Error(errno::EACCES)).code(),3);
        assert_eq!(Failure::new(Stage::Dns, Error(errno::ENOENT)).code(),4);
        assert_eq!(Failure::new(Stage::Tcp, Error(errno::EAGAIN)).code(),5);
        assert_eq!(Failure::new(Stage::Local, Error(errno::EIO)).code(),1);
        let failure = alloc::format!("{}", Failure::new(Stage::Tcp, Error(errno::EPIPE)));
        assert!(failure.contains("connection or network service closed"));
        assert!(!failure.contains("refused"));
    }
}
