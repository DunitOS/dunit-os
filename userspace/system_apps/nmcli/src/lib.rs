#![no_std]

extern crate alloc;

use alloc::vec::Vec;

pub mod diagnostics;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Command<'a> {
    Help,
    Version,
    GeneralStatus,
    Diagnose,
    DeviceStatus,
    DeviceShow(Option<&'a str>),
    WifiList,
    WifiRescan,
    WifiConnect,
}

#[derive(Debug, Eq, PartialEq)]
pub struct InvalidArguments;

pub fn parse_command<'a>(args: &'a [&str]) -> Result<Command<'a>, InvalidArguments> {
    match args {
        [] | ["general"] | ["general", "status"] => Ok(Command::GeneralStatus),
        ["diagnose"] => Ok(Command::Diagnose),
        ["help" | "--help" | "-h"] => Ok(Command::Help),
        ["--version" | "-v"] => Ok(Command::Version),
        ["device" | "dev"] | ["device" | "dev", "status"] => Ok(Command::DeviceStatus),
        ["device" | "dev", "show"] => Ok(Command::DeviceShow(None)),
        ["device" | "dev", "show", interface] if !interface.is_empty() => {
            Ok(Command::DeviceShow(Some(interface)))
        }
        ["device" | "dev", "wifi"] | ["device" | "dev", "wifi", "list"] => Ok(Command::WifiList),
        ["device" | "dev", "wifi", "rescan"] => Ok(Command::WifiRescan),
        ["device" | "dev", "wifi", "connect", ssid]
        | ["--ask", "device" | "dev", "wifi", "connect", ssid]
            if (1..=32).contains(&ssid.len()) =>
        {
            Ok(Command::WifiConnect)
        }
        _ => Err(InvalidArguments),
    }
}

#[derive(Debug)]
pub struct Interface<'a> {
    pub name: &'a str,
    pub link_up: bool,
    fields: &'a str,
}

impl<'a> Interface<'a> {
    pub fn fields(&self) -> impl Iterator<Item = (&'a str, &'a str)> + '_ {
        self.fields
            .split_ascii_whitespace()
            .filter_map(|field| field.split_once('='))
    }

    pub fn state(&self) -> &'static str {
        if !self.link_up {
            "disconnected"
        } else if self.fields().any(|(key, _)| matches!(key, "ipv4" | "ipv6")) {
            "connected"
        } else {
            "connecting"
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
pub struct InvalidStatus;

pub fn parse_status(payload: &str) -> Result<Vec<Interface<'_>>, InvalidStatus> {
    if payload.trim_end() == "none" {
        return Ok(Vec::new());
    }
    let mut interfaces = Vec::<Interface<'_>>::new();
    for line in payload.lines() {
        if !line
            .bytes()
            .all(|byte| byte.is_ascii_graphic() || byte == b' ')
        {
            return Err(InvalidStatus);
        }
        let (name, fields) = line.split_once(' ').ok_or(InvalidStatus)?;
        let index = name.strip_prefix("nic").ok_or(InvalidStatus)?;
        if index.is_empty()
            || !index.bytes().all(|byte| byte.is_ascii_digit())
            || interfaces.iter().any(|item| item.name == name)
        {
            return Err(InvalidStatus);
        }
        let mut link = None;
        for field in fields.split_ascii_whitespace() {
            let (key, value) = field.split_once('=').ok_or(InvalidStatus)?;
            if key.is_empty() || value.is_empty() {
                return Err(InvalidStatus);
            }
            if key == "link" {
                if link.is_some() {
                    return Err(InvalidStatus);
                }
                link = Some(match value {
                    "up" => true,
                    "down" => false,
                    _ => return Err(InvalidStatus),
                });
            }
        }
        interfaces.push(Interface {
            name,
            link_up: link.ok_or(InvalidStatus)?,
            fields,
        });
    }
    if interfaces.is_empty() {
        return Err(InvalidStatus);
    }
    Ok(interfaces)
}

pub fn general_state(interfaces: &[Interface<'_>]) -> &'static str {
    if interfaces
        .iter()
        .any(|interface| interface.state() == "connected")
    {
        "connected"
    } else if interfaces.iter().any(|interface| interface.link_up) {
        "connecting"
    } else {
        "disconnected"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_status_commands_and_rejects_extra_arguments() {
        assert_eq!(parse_command(&[]), Ok(Command::GeneralStatus));
        assert_eq!(parse_command(&["diagnose"]), Ok(Command::Diagnose));
        assert_eq!(
            parse_command(&["diagnose", "online"]),
            Err(InvalidArguments)
        );
        assert_eq!(parse_command(&["dev", "status"]), Ok(Command::DeviceStatus));
        assert_eq!(
            parse_command(&["device", "show", "nic0"]),
            Ok(Command::DeviceShow(Some("nic0")))
        );
        assert_eq!(
            parse_command(&["general", "status", "x"]),
            Err(InvalidArguments)
        );
    }

    #[test]
    fn parses_wifi_requests_without_password_arguments() {
        assert_eq!(
            parse_command(&["dev", "wifi", "list"]),
            Ok(Command::WifiList)
        );
        assert_eq!(
            parse_command(&["--ask", "device", "wifi", "connect", "Studio guest"]),
            Ok(Command::WifiConnect)
        );
        assert_eq!(
            parse_command(&["device", "wifi", "connect", "Studio", "password", "example"]),
            Err(InvalidArguments)
        );
        assert_eq!(
            parse_command(&["device", "wifi", "connect", ""]),
            Err(InvalidArguments)
        );
    }

    #[test]
    fn reflects_link_and_address_from_the_status_reply() {
        let interfaces = parse_status(concat!(
            "nic0 link=down metric=1 ipv4=192.0.2.2/24\n",
            "nic1 link=up metric=2 ll6=fe80:0:0:0:0:0:0:1\n",
            "nic2 link=up metric=3 ipv6=2001:db8:0:0:0:0:0:5/64\n",
        ))
        .unwrap();
        assert_eq!(interfaces[0].state(), "disconnected");
        assert_eq!(interfaces[1].state(), "connecting");
        assert_eq!(interfaces[2].state(), "connected");
        assert_eq!(general_state(&interfaces), "connected");
        assert_eq!(general_state(&interfaces[..2]), "connecting");
        assert_eq!(
            general_state(&parse_status("none\n").unwrap()),
            "disconnected"
        );
    }

    #[test]
    fn rejects_malformed_or_terminal_control_in_status_replies() {
        for reply in [
            "",
            "unmanaged link=up\n",
            "nic0 link=bogus\n",
            "nic0 link=up link=down\n",
            "nic0 link=up mac=\x1b[31m\n",
            "nic0 link=up\nnic0 link=down\n",
        ] {
            assert!(parse_status(reply).is_err(), "accepted {reply:?}");
        }
    }
}
