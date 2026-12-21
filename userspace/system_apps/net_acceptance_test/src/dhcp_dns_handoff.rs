//! Developer-only native DHCP DNS witness using the existing scoped grant.
use dunit::{
    errno, fs,
    net::{query_routes, query_status, resolve_ipv4_timeout, IcmpSocket, IpAddr, Ipv4Addr, NetGrant},
    time::{self, Duration, Instant},
    Error, Result,
};

const NAME: &str = "handoff.test";
const PENDING: &str = "pending.handoff.test";
const PEER: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 1);
const FIRST: &str = "ipv4=192.0.2.2/24";
const SECOND: &str = "ipv4=192.0.2.3/24";
const A: &str = "dns4=192.0.2.53";
const B: &str = "dns4=192.0.2.54";
const ANSWER_A: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 70);
const ANSWER_B: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 71);
const STATUS_TIMEOUT: Duration = Duration::from_secs(2);
const PHASE_TIMEOUT: Duration = Duration::from_secs(32);
const DNS_TIMEOUT: Duration = Duration::from_secs(6);
const TTL: Duration = Duration::from_secs(180);

pub(super) fn enabled() -> Result<bool> {
    match fs::read_bounded("/system/boot-services/net-dhcp-dns-handoff-v1", 32) {
        Ok(data) => {
            check(data == b"DUNIT-DHCP-DNS-HANDOFF-V1\n", "fixture selector")?;
            Ok(true)
        }
        Err(Error(errno::ENOENT)) => Ok(false),
        Err(error) => Err(error),
    }
}

fn check(condition: bool, stage: &str) -> Result<()> {
    if !condition {
        dunit::println!("[NET-DHCP-DNS] FAIL {stage}")?;
        return Err(Error(errno::EIO));
    }
    Ok(())
}

fn wait_view(grant: &NetGrant, expected: Option<(&str, &str)>) -> Result<()> {
    let start = Instant::now()?;
    loop {
        match query_status(grant, STATUS_TIMEOUT) {
            Ok(status) => {
                let mut lines = status.lines();
                if let Some(line) = lines.next().filter(|_| lines.next().is_none()) {
                    let fields = || line.split_ascii_whitespace();
                    let ipv4 = fields().filter(|field| field.starts_with("ipv4=")).count();
                    let dns4 = fields().filter(|field| field.starts_with("dns4=")).count();
                    let matches = match expected {
                        Some((ip, dns)) => ipv4 == 1 && dns4 == 1
                            && fields().any(|field| field == ip)
                            && fields().any(|field| field == dns),
                        None => ipv4 == 0 && dns4 == 0,
                    };
                    if matches && line.starts_with("nic0 ") && fields().any(|field| field == "link=up") {
                        let routes = query_routes(grant, STATUS_TIMEOUT)?;
                        let mut v4 = routes.lines().filter(|route| route.starts_with("v4 "));
                        let ready = if expected.is_some() {
                            v4.any(|route| route.starts_with("v4 192.0.2.0/24 dev nic0 ")
                                && route.ends_with("link up"))
                        } else {
                            v4.next().is_none()
                        };
                        if ready {
                            return Ok(());
                        }
                    }
                }
            }
            Err(Error(errno::EAGAIN | errno::ENOENT | errno::EPIPE)) => {}
            Err(error) => return Err(error),
        }
        check(start.elapsed()? < PHASE_TIMEOUT, "status or routes timeout")?;
        time::sleep(Duration::from_millis(40))?;
    }
}

fn barrier(grant: &NetGrant, seq: u16, text: &[u8]) -> Result<()> {
    let mut socket = IcmpSocket::open(grant)?;
    let target = IpAddr::V4(PEER);
    let (source, sequence, _) = socket.ping(target, seq, text, PHASE_TIMEOUT)?;
    check(source == target && sequence == seq, "isolated ICMP witness")
}

pub(super) fn run(grant: &NetGrant) -> Result<()> {
    wait_view(grant, Some((FIRST, A)))?;
    barrier(grant, 10, b"handoff-lease-a-ready")?;
    let cache_start = Instant::now()?;
    check(resolve_ipv4_timeout(grant, NAME, DNS_TIMEOUT)? == ANSWER_A, "first answer A")?;
    dunit::println!("[NET-DHCP-DNS] A: 192.0.2.2 DNS 192.0.2.53 answer 192.0.2.70")?;

    barrier(grant, 1, b"handoff-renewed")?;
    wait_view(grant, Some((FIRST, A)))?;
    check(resolve_ipv4_timeout(grant, NAME, DNS_TIMEOUT)? == ANSWER_A, "unchanged renewal cache")?;
    dunit::println!("[NET-DHCP-DNS] unchanged renewal: cached 192.0.2.70")?;

    // Peer holds the next renewal ACK until this distinct ordinary query is
    // on wire, then changes option 6 without sending an answer to old work.
    barrier(grant, 2, b"handoff-change")?;
    let pending = Instant::now()?;
    let result = resolve_ipv4_timeout(grant, PENDING, DNS_TIMEOUT);
    // The usual SDK timeout is also EAGAIN: reject that as a false retirement.
    check(result == Err(Error(errno::EAGAIN)) && pending.elapsed()? < DNS_TIMEOUT,
          "pending A must retire before the DNS call's own deadline")?;
    dunit::println!("[NET-DHCP-DNS] pending A retired: EAGAIN")?;
    wait_view(grant, Some((FIRST, B)))?;
    check(resolve_ipv4_timeout(grant, NAME, DNS_TIMEOUT)? == ANSWER_B, "same-address answer B")?;
    dunit::println!("[NET-DHCP-DNS] B: 192.0.2.2 DNS 192.0.2.54 answer 192.0.2.71")?;

    wait_view(grant, None)?;
    check(resolve_ipv4_timeout(grant, NAME, DNS_TIMEOUT) == Err(Error(errno::EPIPE)),
          "withdrawn lease must reject DNS with EPIPE")?;
    dunit::println!("[NET-DHCP-DNS] withdrawn: no IPv4, route or DNS; lookup EPIPE")?;

    wait_view(grant, Some((SECOND, B)))?;
    barrier(grant, 11, b"handoff-lease-b-ready")?;
    check(resolve_ipv4_timeout(grant, NAME, DNS_TIMEOUT)? == ANSWER_B, "new-address answer B")?;
    check(cache_start.elapsed()? < TTL, "fixture did not finish inside original TTL")?;
    dunit::println!("[NET-DHCP-DNS] B: 192.0.2.3 DNS 192.0.2.54 answer 192.0.2.71")?;
    barrier(grant, 3, b"handoff-complete")?;
    dunit::println!("[NET-DHCP-DNS] complete")
}
