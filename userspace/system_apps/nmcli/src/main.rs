//! Dunit command-line client for the scoped network service.
#![no_std]
#![no_main]

extern crate alloc;

use alloc::{string::String, vec::Vec};
use dunit::{
    args::args,
    env, errno,
    io::{self, Write},
    net::{query_routes, query_status, NetGrant},
    process,
    time::{sleep, Duration, Instant},
    Error, Result,
};
use nmcli::{
    diagnostics::{query_error, render, should_query_routes, QueryStage, Routes},
    general_state, parse_command, parse_status, Command, Interface,
};

const HELP: &str = "\
Usage: nmcli [general status | device status | device show [nicN]]\n\
       nmcli diagnose (read-only; requires network status permission)\n\
       nmcli device wifi [list | rescan]\n\
       nmcli --ask device wifi connect SSID\n\
       nmcli --help | --version\n";
const GRANT_TIMEOUT: Duration = Duration::from_secs(15);
const STATUS_TIMEOUT: Duration = Duration::from_secs(10);
const STATUS_RETRY_DELAY: Duration = Duration::from_millis(50);
const ROUTES_TIMEOUT: Duration = Duration::from_secs(3);

fn acquire_grant() -> Result<NetGrant> {
    if let Some(grant) = env::var("DUNIT_NET_GRANT")?
        .and_then(|value| value.parse::<u32>().ok())
        .filter(|&handle| handle != 0)
    {
        return NetGrant::from_raw_handle(grant);
    }
    let supervisor = env::var("DUNIT_NET_SUPERVISOR")?
        .and_then(|value| value.parse::<u32>().ok())
        .filter(|&pid| pid != 0)
        .ok_or(Error(errno::EACCES))?;

    let started = Instant::now()?;
    let mut message = [0u8; 256];
    loop {
        let remaining = GRANT_TIMEOUT.saturating_sub(started.elapsed()?);
        if remaining.is_zero() {
            return Err(Error(errno::EAGAIN));
        }
        let (mut sender, mut attachment) = (0, 0);
        let received = libdunit::ipc_recv_handle_blocking(
            &mut message,
            &mut sender,
            &mut attachment,
            remaining.as_millis().max(1) as u64,
        );
        if attachment != 0 {
            let _ = libdunit::handle_close(attachment);
        }
        if received == errno::EAGAIN {
            continue;
        }
        if received < 0 {
            return Err(Error(received));
        }
        if sender == supervisor && attachment == 0 && received == 4 {
            return NetGrant::from_raw_handle(u32::from_le_bytes(message[..4].try_into().unwrap()));
        }
    }
}

fn show(interface: &Interface<'_>) -> Result<()> {
    dunit::println!("GENERAL.DEVICE:\t{}", interface.name)?;
    dunit::println!("GENERAL.TYPE:\tethernet")?;
    dunit::println!("GENERAL.STATE:\t{}", interface.state())?;
    for (key, value) in interface.fields() {
        let label = match key {
            "mac" => "GENERAL.HWADDR",
            "ipv4" => "IP4.ADDRESS",
            "ll6" | "ipv6" => "IP6.ADDRESS",
            "dns4" => "IP4.DNS",
            "dns6" => "IP6.DNS",
            _ => continue,
        };
        dunit::println!("{label}:\t{value}")?;
    }
    Ok(())
}

fn query_status_ready(grant: &NetGrant) -> Result<String> {
    let started = Instant::now()?;
    loop {
        let remaining = STATUS_TIMEOUT.saturating_sub(started.elapsed()?);
        if remaining.is_zero() {
            return Err(Error(errno::EAGAIN));
        }
        match query_status(grant, remaining) {
            Err(Error(errno::EPIPE)) => {
                // The supervisor can deliver the grant before netd registers.
                let delay = STATUS_TIMEOUT
                    .saturating_sub(started.elapsed()?)
                    .min(STATUS_RETRY_DELAY);
                if !delay.is_zero() {
                    sleep(delay)?;
                }
            }
            result => return result,
        }
    }
}

fn status_command(command: Command<'_>) -> Result<()> {
    let grant = acquire_grant()?;
    let payload = query_status_ready(&grant)?;
    let interfaces = parse_status(&payload).map_err(|_| Error(errno::EIO))?;
    match command {
        Command::GeneralStatus => {
            dunit::println!("STATE\tCONNECTIVITY")?;
            dunit::println!("{}\tunknown", general_state(&interfaces))
        }
        Command::DeviceStatus => {
            dunit::println!("DEVICE\tTYPE\tSTATE")?;
            for interface in &interfaces {
                dunit::println!("{}\tethernet\t{}", interface.name, interface.state())?;
            }
            Ok(())
        }
        Command::DeviceShow(Some(name)) => {
            let interface = interfaces
                .iter()
                .find(|interface| interface.name == name)
                .unwrap_or_else(|| leave(10, "device not found"));
            show(interface)
        }
        Command::DeviceShow(None) => {
            for interface in &interfaces {
                show(interface)?;
            }
            Ok(())
        }
        _ => Err(Error(errno::EINVAL)),
    }
}

fn diagnose_error(stage: QueryStage, Error(code): Error) -> ! {
    let (status, message) = query_error(stage, code);
    leave(status, message)
}

fn diagnose_command() -> Result<()> {
    let grant = acquire_grant().unwrap_or_else(|error| diagnose_error(QueryStage::Grant, error));
    let payload = query_status_ready(&grant)
        .unwrap_or_else(|error| diagnose_error(QueryStage::Status, error));
    let interfaces = parse_status(&payload).unwrap_or_else(|_| {
        leave(
            1,
            "network diagnostics unavailable: invalid response from netd",
        )
    });
    let routes;
    let route_evidence = if should_query_routes(&interfaces) {
        routes = query_routes(&grant, ROUTES_TIMEOUT);
        match &routes {
            Ok(reply) => Routes::Reply(reply),
            Err(_) => Routes::Unavailable,
        }
    } else {
        Routes::NotQueried
    };
    dunit::print!("{}", render(&interfaces, route_evidence))
}

fn leave(code: i32, message: &str) -> ! {
    let _ = writeln!(io::stderr(), "nmcli: {message}");
    process::exit(code)
}

#[dunit::main]
fn main() -> Result<()> {
    let arguments = args()?;
    let args: Vec<&str> = arguments
        .iter()
        .skip(1)
        .map(|value| value.as_str())
        .collect();
    let command =
        parse_command(&args).unwrap_or_else(|_| leave(2, "invalid arguments. See nmcli --help"));
    match command {
        Command::Help => dunit::print!("{HELP}"),
        Command::Diagnose => diagnose_command(),
        Command::Version => dunit::println!("nmcli (Dunit) {}", env!("CARGO_PKG_VERSION")),
        Command::WifiList | Command::WifiRescan | Command::WifiConnect => {
            leave(8, "Wi-Fi control service is unavailable (EOPNOTSUPP)")
        }
        _ => match status_command(command) {
            Ok(()) => Ok(()),
            Err(Error(errno::EACCES | errno::EPERM)) => {
                leave(1, "network status permission denied")
            }
            Err(Error(errno::EAGAIN)) => leave(3, "network status timed out"),
            Err(error) => {
                let _ = writeln!(io::stderr(), "nmcli: network status query failed ({error})");
                process::exit(1)
            }
        },
    }
}
