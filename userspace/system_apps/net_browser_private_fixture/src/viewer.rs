//! Sealed scope-2 worker and the parent of the one sealed real compositor.
use super::*;
use dunit::browser::{write_pipe_frame, FetchRequest, Method, ResourceIntent};
use libdunit::private_viewer_fixture as wire;

const LAUNCH_BUDGET: Duration = Duration::from_secs(120);

fn request_once(request: &Fd, reply: &Fd, grant: &NetGrant, fetch: bool) -> Result<()> {
    // Pre-Fetch close is EOF with no input. Fetch closes its request end after
    // one bounded frame. No decoder or socket is entered on empty input.
    let incoming = read_to_eof_with(request, 4 + wire::REQUEST_LIMIT, LAUNCH_BUDGET)?;
    if !fetch {
        return require(incoming.is_empty());
    }
    let (size, frame) = incoming.split_at_checked(4).ok_or(Error(errno::EIO))?;
    require(u32::from_le_bytes(size.try_into().unwrap()) as usize == frame.len())?;
    let request = FetchRequest::decode(frame).map_err(|_| Error(errno::EINVAL))?;
    require(
        request.method == Method::Get
            && request.intent == ResourceIntent::Document
            && request.url == URL
            && request.url == wire::URL
            && !request.bypass_cache
            && request.body.is_empty()
            && request.headers.len() == 1
            && request.headers[0].name == "Accept"
            && request.headers[0].value == "text/plain",
    )?;
    let Some(roots) = load_fixture_trust() else {
        write_pipe_frame(reply.0 as usize, &[wire::UNAVAILABLE])?;
        return Err(Error(errno::EACCES));
    };
    let Ok(body) = fetch_fixture_body(grant, roots) else {
        write_pipe_frame(reply.0 as usize, &[wire::FAILED])?;
        return Err(Error(errno::EIO));
    };
    require(body.len() <= wire::BODY_LIMIT)?;
    let mut result = vec![wire::BODY];
    result.extend_from_slice(&body);
    write_pipe_frame(reply.0 as usize, &result)
}

pub(super) fn run(case: &str) -> Result<()> {
    let fetch = case == "viewer-fetch";
    if !fetch {
        require(matches!(fs::metadata(ROOTS), Err(Error(errno::ENOENT))))?;
    }
    let grant = receive_grant()?;
    let (request, request_write) = pipe()?;
    let (reply_read, reply) = pipe()?;
    let (done, done_write) = pipe()?;
    let args = [request_write.0, reply_read.0, done_write.0].map(|fd| format!("{fd}"));
    let actions = [request_write.0, reply_read.0, done_write.0]
        .map(|fd| SpawnAction::Dup { src: fd, dst: fd });
    let mut compositor = Child::spawn_private_fixture(
        wire::COMPOSITOR,
        &[
            wire::COMPOSITOR,
            "--private-viewer",
            &args[0],
            &args[1],
            &args[2],
        ],
        &actions,
    )?;
    drop((request_write, reply_read, done_write));
    let outcome = request_once(&request, &reply, &grant, fetch);
    drop((request, reply, grant));
    let viewer = outcome.and_then(|()| {
        let receipt = read_to_eof_with(&done, 5, LAUNCH_BUDGET)?;
        let [a, b, c, d, 1] = receipt[..] else {
            return Err(Error(errno::EIO));
        };
        let pid = u32::from_le_bytes([a, b, c, d]);
        require(pid != 0)?;
        Ok(pid)
    });
    let stopped = compositor.terminate_and_wait();
    let pid = viewer?;
    stopped?;
    dunit::println!("[PRIVATE-VIEWER] worker case={case} pid={pid} renderer and compositor reaped")
}
