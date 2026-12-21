//! Private qualification binary, never a release application or network daemon.
#![no_std]
#![no_main]

extern crate alloc;

mod session;
#[cfg(feature = "private-viewer-fixture")]
mod viewer;

use alloc::{format, vec, vec::Vec};
use dunit::{
    args, cert, env, errno, fs,
    http::{Client, Limits, Scheme},
    net::NetGrant,
    process::Child,
    time::{realtime_secs, Duration, Instant},
    Error, Result,
};
use dunit_socket_abi::{Options, PROTO_TCP, VERSION_V2};
use libdunit::{self as sys, process::SpawnAction, wait_set};

const EXE: &str = "/system/libexec/net_browser_private_fixture";
const CASE: &str = "/system/boot-services/browser-private-fixture.case";
const ROOTS: &str = "/system/boot-services/browser-private-fixture-roots.dcrt";
const URL: &str = "https://https.du.net.test/viewer";
const EXPECTED_BODY: &[u8] = b"Dunit OS Isolated Browser Viewer: TLS 1.3 verified response body!";
const PIPE_NONBLOCK_CLOEXEC: usize = 64 | 128;
const GET_FD: usize = 0;
const SET_FD: usize = 1;
const GET_STATUS: usize = 2;
const PIPE: usize = 6;
const TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Case {
    Fetch,
    NoTrust,
    Close,
}

impl Case {
    fn parse(value: &str) -> Result<Self> {
        match value {
            "fetch" => Ok(Self::Fetch),
            "missing-trust" => Ok(Self::NoTrust),
            "close" => Ok(Self::Close),
            _ => Err(Error(errno::EINVAL)),
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Fetch => "fetch",
            Self::NoTrust => "missing-trust",
            Self::Close => "close",
        }
    }
}

fn require(condition: bool) -> Result<()> {
    condition.then_some(()).ok_or(Error(errno::EIO))
}

fn checked(code: isize) -> Result<usize> {
    usize::try_from(code).map_err(|_| Error(code))
}

fn fcntl(fd: usize, cmd: usize, arg: usize) -> isize {
    sys::syscall3(sys::SYSCALL_FCNTL, fd, cmd, arg)
}

struct Fd(u32);

impl Drop for Fd {
    fn drop(&mut self) {
        let _ = sys::close(self.0 as usize);
    }
}

fn pipe() -> Result<(Fd, Fd)> {
    let mut ends = [0u32; 2];
    // Use native Fcntl pipe creation: legacy Pipe ignores flags.
    checked(fcntl(
        PIPE_NONBLOCK_CLOEXEC,
        PIPE,
        ends.as_mut_ptr() as usize,
    ))?;
    let (read, write) = (Fd(ends[0]), Fd(ends[1]));
    require(fcntl(read.0 as usize, GET_FD, 0) == 1 && fcntl(write.0 as usize, GET_FD, 0) == 1)?;
    Ok((read, write))
}

fn remaining(started: Instant) -> Result<u64> {
    remaining_with(started, TIMEOUT)
}

fn remaining_with(started: Instant, budget: Duration) -> Result<u64> {
    budget
        .checked_sub(started.elapsed()?)
        .filter(|rem| !rem.is_zero())
        .map(|rem| rem.as_nanos() as u64)
        .ok_or(Error(errno::EAGAIN))
}

fn read_to_eof(fd: &Fd, limit: usize) -> Result<Vec<u8>> {
    read_to_eof_with(fd, limit, TIMEOUT)
}

fn read_to_eof_with(fd: &Fd, limit: usize, budget: Duration) -> Result<Vec<u8>> {
    let started = Instant::now()?;
    let mut data = vec![0; limit + 1];
    let mut count = 0;
    loop {
        let ns = remaining_with(started, budget)?;
        let n = sys::read(fd.0 as usize, &mut data[count..]);
        if n == 0 {
            data.truncate(count);
            return Ok(data);
        }
        if n == errno::EAGAIN {
            wait_set::wait(
                &[wait_set::Interest::descriptor(fd.0, wait_set::READ, 0)],
                &mut [wait_set::Event::default()],
                ns,
            )
            .map_err(Error)?;
            continue;
        }
        count += checked(n)?;
        if count > limit {
            return Err(Error(errno::EMSGSIZE));
        }
    }
}

fn send(fd: &Fd, data: &[u8]) -> Result<()> {
    // At most a one-byte request or 1 KiB response on a new, empty pipe.
    require(checked(sys::write(fd.0 as usize, data))? == data.len())
}

fn receive_grant() -> Result<NetGrant> {
    let parent = env::var("DUNIT_NET_SUPERVISOR")?
        .and_then(|id| id.parse::<u32>().ok())
        .filter(|&id| id != 0)
        .ok_or(Error(errno::EACCES))?;
    let started = Instant::now()?;
    loop {
        let ns = remaining(started)?;
        let mut bytes = [0; 256];
        let (mut sender, mut attachment) = (0, 0);
        let count = sys::ipc_recv_handle(&mut bytes, &mut sender, &mut attachment);
        if count == errno::EAGAIN {
            wait_set::wait(
                &[wait_set::Interest::ipc(0)],
                &mut [wait_set::Event::default()],
                ns,
            )
            .map_err(Error)?;
            continue;
        }
        let count = checked(count)?;
        if attachment != 0 {
            let _ = sys::handle_close(attachment);
        } else if sender == parent && count == 4 {
            return NetGrant::from_raw_handle(u32::from_le_bytes(bytes[..4].try_into().unwrap()));
        }
    }
}

fn no_net() -> Result<()> {
    require(env::var("DUNIT_NET_ROOT")?.is_none_or(|value| value.is_empty()))?;
    let status = sys::net_socket_open(0, PROTO_TCP, &Options::encode_version(VERSION_V2));
    if status >= 0 {
        let _ = sys::close(status as usize);
    }
    require(matches!(
        status,
        errno::EBADF | errno::EACCES | errno::EPERM
    ))
}

fn load_fixture_trust() -> Option<Vec<cert::Certificate>> {
    let store = cert::load_store_blob(ROOTS).ok()?;
    (!store.anchors().is_empty() && realtime_secs().is_ok()).then(|| store.anchors().to_vec())
}

fn fetch_fixture_body(grant: &NetGrant, roots: Vec<cert::Certificate>) -> core::result::Result<Vec<u8>, ()> {
    let limits = Limits {
        max_headers: 32,
        max_header_bytes: 4096,
        max_body_bytes: session::MAX_BODY,
        max_decompressed_bytes: session::MAX_BODY,
        max_redirects: 0,
        max_idle_connections: 0,
        ..Limits::default()
    };
    // Existing verified HTTPS API as a black box, with one sealed fixture
    // destination and one call; no caller URL, redirect or replay.
    let response = Client::with_roots(grant, roots, limits, Duration::from_secs(10))
        .get(URL).map_err(|_| ())?;
    (response.status == 200 && response.url.scheme == Scheme::Https && response.body == EXPECTED_BODY)
        .then_some(response.body).ok_or(())
}

fn process_reply(request: &Fd, reply: &Fd, grant: &NetGrant, case: Case) -> Result<()> {
    let request = read_to_eof(request, 1)?;
    let result = session::run(&request, load_fixture_trust, |roots| fetch_fixture_body(grant, roots));
    match (case, result) {
        (Case::Close, session::Outcome::Closed) => Ok(()),
        (Case::NoTrust, session::Outcome::Unavailable) => send(reply, &[session::UNAVAILABLE]),
        (Case::Fetch, session::Outcome::Body(body)) => {
            let mut out = vec![session::BODY];
            out.extend_from_slice(&body);
            send(reply, &out)
        }
        (_, session::Outcome::Failed) => {
            send(reply, &[session::FAILED])?;
            Err(Error(errno::EIO))
        }
        _ => Err(Error(errno::EINVAL)),
    }
}

fn ensure_reaped(child: &mut Child) -> Result<()> {
    match child.wait_timeout(TIMEOUT) {
        Ok(Some(status)) => require(status.success()),
        other => {
            child.terminate_and_wait()?;
            other.and(Err(Error(errno::EAGAIN)))
        }
    }
}

fn worker() -> Result<()> {
    let cfg = fs::read_bounded(CASE, 32)?;
    let name = core::str::from_utf8(&cfg).map_err(|_| Error(errno::EINVAL))?.trim();
    #[cfg(feature = "private-viewer-fixture")]
    if matches!(name, "viewer-fetch" | "viewer-close") {
        return viewer::run(name);
    }
    let case = Case::parse(name)?;
    if case != Case::Fetch {
        require(matches!(fs::metadata(ROOTS), Err(Error(errno::ENOENT))))?;
    }
    let grant = receive_grant()?;
    let (request, request_write) = pipe()?;
    let (reply_read, reply) = pipe()?;
    let req_arg = format!("{}", request_write.0);
    let rep_arg = format!("{}", reply_read.0);
    let env = [
        "DUNIT_NET_ROOT=",
        "DUNIT_NET_SUPERVISOR=",
        "DUNIT_NET_COUNT=",
    ];

    // The test's ordinary launch receives no action to retain either FD.
    let mut ordinary =
        Child::spawn_with_actions(EXE, &[EXE, "ordinary", &req_arg, &rep_arg], &env, &[])?;
    ensure_reaped(&mut ordinary)?;

    // The trusted fixture launcher deliberately retains only the actual bridge's
    // two ends. Neither FD number nor executable argument grants authority.
    let actions = [request_write.0, reply_read.0].map(|fd| SpawnAction::Dup { src: fd, dst: fd });
    let mut child = Child::spawn_with_actions(
        EXE,
        &[EXE, "bridge", case.label(), &req_arg, &rep_arg],
        &env,
        &actions,
    )?;
    drop(request_write);
    drop(reply_read);
    let result = process_reply(&request, &reply, &grant, case);
    drop(request);
    drop(reply); // parent owns the last writer; EOF terminates the bridge's reply
    drop(grant);
    let reaped = ensure_reaped(&mut child);
    result?;
    reaped?;
    dunit::println!(
        "[BROWSER-PRIVATE-FIXTURE] case={} worker and bridge complete",
        case.label()
    )
}

fn parse_fd(value: &str) -> Result<u32> {
    value.parse().map_err(|_| Error(errno::EINVAL))
}

fn bridge(case: Case, request: Fd, reply: Fd) -> Result<()> {
    no_net()?;
    require(checked(fcntl(request.0 as usize, GET_STATUS, 0))? & 3 == 2)?;
    require(checked(fcntl(reply.0 as usize, GET_STATUS, 0))? & 3 == 1)?;
    checked(fcntl(request.0 as usize, SET_FD, 1))?;
    checked(fcntl(reply.0 as usize, SET_FD, 1))?;
    if case != Case::Close {
        send(&request, &[session::FETCH])?;
    }
    drop(request);
    let result = read_to_eof(&reply, session::MAX_BODY + 1)?;
    match case {
        Case::Close => require(result.is_empty()),
        Case::NoTrust => require(result == [session::UNAVAILABLE]),
        Case::Fetch => require(result.split_first() == Some((&session::BODY, EXPECTED_BODY))),
    }
}

#[dunit::main]
fn main() -> Result<()> {
    let argv = args::args()?;
    let result = match argv.get(1..).unwrap_or_default() {
        [] => worker(),
        [mode, request, reply] if mode == "ordinary" => {
            no_net()?;
            let off = [parse_fd(request)?, parse_fd(reply)?];
            require(
                off.into_iter()
                    .all(|fd| fcntl(fd as usize, GET_FD, 0) == errno::EBADF),
            )?;
            dunit::println!("[BROWSER-PRIVATE-FIXTURE] ordinary child received no channel or grant")
        }
        [mode, case, request, reply] if mode == "bridge" => bridge(
            Case::parse(case)?,
            Fd(parse_fd(request)?),
            Fd(parse_fd(reply)?),
        ),
        _ => Err(Error(errno::EINVAL)),
    };
    if let Err(error) = &result {
        dunit::println!("[BROWSER-PRIVATE-FIXTURE] FAIL {}", error.raw_os_error())?;
    }
    result
}
