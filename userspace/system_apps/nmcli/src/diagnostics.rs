//! Human-readable interpretation of the existing scoped netd status replies.
use alloc::string::String;
use core::{
    fmt::Write,
    net::{IpAddr, Ipv4Addr},
};
use dunit::errno;

use super::Interface;

#[derive(Clone, Copy)]
pub enum QueryStage {
    Grant,
    Status,
}

pub fn query_error(stage: QueryStage, code: isize) -> (i32, &'static str) {
    match (stage, code) {
        (_, errno::EACCES | errno::EPERM) => (
            1,
            "network diagnostics unavailable: this session has no network status permission",
        ),
        (QueryStage::Grant, errno::EAGAIN) => (
            3,
            "network diagnostics unavailable: timed out waiting for network status permission",
        ),
        (QueryStage::Status, errno::EAGAIN | errno::EPIPE) => {
            (3, "network diagnostics unavailable: netd did not respond")
        }
        (QueryStage::Grant, _) => (
            1,
            "network diagnostics unavailable: could not obtain network status permission",
        ),
        (QueryStage::Status, _) => (
            1,
            "network diagnostics unavailable: could not read network status from netd",
        ),
    }
}

pub enum Routes<'a> {
    NotQueried,
    Unavailable,
    Reply(&'a str),
}

fn ipv4<'a>(interface: &Interface<'a>) -> Option<&'a str> {
    interface.fields().find_map(|(key, value)| {
        if key != "ipv4" {
            return None;
        }
        let (addr, prefix) = value.split_once('/')?;
        let addr = addr.parse::<Ipv4Addr>().ok()?;
        (!addr.is_unspecified() && prefix.parse::<u8>().is_ok_and(|prefix| prefix <= 32))
            .then_some(value)
    })
}

pub fn should_query_routes(interfaces: &[Interface<'_>]) -> bool {
    interfaces
        .iter()
        .any(|nic| nic.link_up && ipv4(nic).is_some())
}

fn active_default_reported(interfaces: &[Interface<'_>], reply: &str) -> Option<bool> {
    // The telemetry buffer is bounded and status/routes are separate snapshots.
    // Report only a default route actually observed on a matching active NIC.
    if reply.trim_end() == "none" {
        return Some(false);
    }
    let mut observed = false;
    let mut saw_row = false;
    for line in reply.lines() {
        if !line
            .bytes()
            .all(|byte| byte.is_ascii_graphic() || byte == b' ')
        {
            return None;
        }
        let mut words = line.split_ascii_whitespace();
        saw_row = true;
        let family = words.next()?;
        let network = words.next()?;
        if !matches!(family, "v4" | "v6") {
            return None;
        }
        if family != "v4" || network != "0.0.0.0/0" {
            continue;
        }
        if words.next()? != "via" {
            return None;
        }
        let gateway = words.next()?;
        if gateway != "on-link" && gateway.parse::<Ipv4Addr>().is_err() {
            return None;
        }
        if words.next()? != "dev" {
            return None;
        }
        let device = words.next()?;
        if words.next()? != "metric"
            || words.next()?.parse::<u32>().is_err()
            || words.next()? != "link"
        {
            return None;
        }
        let link = words.next()?;
        if !matches!(link, "up" | "down") || words.next().is_some() {
            return None;
        }
        if link == "up" {
            observed |= interfaces
                .iter()
                .any(|nic| nic.name == device && nic.link_up && ipv4(nic).is_some());
        }
    }
    saw_row.then_some(observed)
}

pub fn render(interfaces: &[Interface<'_>], routes: Routes<'_>) -> String {
    let mut out = String::new();
    if interfaces.is_empty() {
        out.push_str("No interfaces reported by netd.\n");
    }
    for nic in interfaces {
        if !nic.link_up {
            let _ = writeln!(out, "{}: link down", nic.name);
            continue;
        }
        match ipv4(nic) {
            Some(ip) => {
                let _ = writeln!(out, "{}: link up; IPv4 {}", nic.name, ip);
            }
            None => {
                let _ = writeln!(out, "{}: link up; no IPv4 address reported", nic.name);
            }
        }
        let configured_dns = nic
            .fields()
            .any(|(key, address)| match address.parse::<IpAddr>() {
                Ok(IpAddr::V4(ip)) => key == "dns4" && !ip.is_unspecified(),
                Ok(IpAddr::V6(ip)) => key == "dns6" && !ip.is_unspecified(),
                Err(_) => false,
            });
        let dns = if configured_dns {
            "reported"
        } else {
            "not reported"
        };
        let _ = writeln!(out, "{}: DNS servers {}", nic.name, dns);
    }
    let route = match routes {
        Routes::NotQueried => "not checked (no active IPv4 address reported)",
        Routes::Unavailable => "information unavailable",
        Routes::Reply(reply) => match active_default_reported(interfaces, reply) {
            Some(true) => "reported on an active interface",
            Some(false) => "not reported on an active interface",
            None => "information unavailable",
        },
    };
    let _ = writeln!(out, "IPv4 default route: {route}");
    out.push_str("DNS and Internet reachability: not tested\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse_status;

    #[test]
    fn permission_denial_timeout_and_transport_errors_never_infer_network_state() {
        assert_eq!(
            query_error(QueryStage::Grant, errno::EACCES),
            (
                1,
                "network diagnostics unavailable: this session has no network status permission",
            )
        );
        assert_eq!(
            query_error(QueryStage::Status, errno::EPERM),
            query_error(QueryStage::Grant, errno::EACCES)
        );
        assert_eq!(
            query_error(QueryStage::Grant, errno::EAGAIN),
            (
                3,
                "network diagnostics unavailable: timed out waiting for network status permission",
            )
        );
        assert_eq!(
            query_error(QueryStage::Status, errno::EPIPE),
            (3, "network diagnostics unavailable: netd did not respond",)
        );
        assert_eq!(
            query_error(QueryStage::Status, errno::EIO),
            (
                1,
                "network diagnostics unavailable: could not read network status from netd",
            )
        );
    }

    #[test]
    fn a_valid_empty_reply_is_different_from_a_missing_or_malformed_reply() {
        let nics = parse_status("none\n").unwrap();
        assert!(!should_query_routes(&nics));
        assert_eq!(
            render(&nics, Routes::NotQueried),
            concat!(
                "No interfaces reported by netd.\n",
                "IPv4 default route: not checked (no active IPv4 address reported)\n",
                "DNS and Internet reachability: not tested\n",
            )
        );
        for reply in ["", "invalid", "netd not responding\n"] {
            assert!(parse_status(reply).is_err());
        }
    }

    #[test]
    fn link_down_hides_stale_addresses_and_link_up_does_not_imply_a_lease() {
        let nics = parse_status(concat!(
            "nic0 link=down ipv4=192.0.2.2/24 dns4=192.0.2.1\n",
            "nic1 link=up ll6=fe80::1 dns6=2001:db8::53\n",
            "nic2 link=up ipv4=0.0.0.0/24 dns4=nope\n",
        ))
        .unwrap();
        assert!(!should_query_routes(&nics));
        assert_eq!(
            render(&nics, Routes::NotQueried),
            concat!(
                "nic0: link down\n",
                "nic1: link up; no IPv4 address reported\n",
                "nic1: DNS servers reported\n",
                "nic2: link up; no IPv4 address reported\n",
                "nic2: DNS servers not reported\n",
                "IPv4 default route: not checked (no active IPv4 address reported)\n",
                "DNS and Internet reachability: not tested\n",
            )
        );
    }

    #[test]
    fn routes_are_observations_not_connectivity_or_dns_probes() {
        let nics = parse_status("nic0 link=up ipv4=192.0.2.2/24 dns4=192.0.2.1\n").unwrap();
        assert!(should_query_routes(&nics));
        let present = "v4 0.0.0.0/0 via 192.0.2.1 dev nic0 metric 10 link up\n";
        assert_eq!(
            render(&nics, Routes::Reply(present)),
            concat!(
                "nic0: link up; IPv4 192.0.2.2/24\n",
                "nic0: DNS servers reported\n",
                "IPv4 default route: reported on an active interface\n",
                "DNS and Internet reachability: not tested\n",
            )
        );
        for reply in [
            "none\n",
            "v4 192.0.2.0/24 dev nic0 metric 10 link up\n",
            "v6 0:0:0:0:0:0:0:0/0 via fe80::1 dev nic0 metric 10 link up\n",
            "v4 0.0.0.0/0 via 192.0.2.1 dev nic0 metric 10 link down\n",
            "v4 0.0.0.0/0 via 192.0.2.1 dev nic1 metric 10 link up\n",
        ] {
            assert!(render(&nics, Routes::Reply(reply))
                .contains("IPv4 default route: not reported on an active interface"));
        }
        for routes in [
            Routes::Unavailable,
            Routes::Reply(""),
            Routes::Reply("v4 0.0.0.0/0 via wrong dev nic0 metric 10 link up\n"),
            Routes::Reply("v4 0.0.0.0/0 via \x1b[31m dev nic0 metric 10 link up\n"),
        ] {
            assert!(render(&nics, routes).contains("IPv4 default route: information unavailable"));
        }
    }
}
