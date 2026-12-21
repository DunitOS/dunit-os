//! Test-only private transport for the actual Viewer's ordinary Fetch action.
use alloc::{string::String, vec};
use dunit::{
    browser::{read_pipe_frame, write_pipe_frame, FetchRequest, Header, Method, ResourceIntent},
    errno, Error, Result,
};
use libdunit::private_viewer_fixture as wire;

pub(super) struct Channel {
    request: wire::End,
    reply: wire::End,
}

impl Channel {
    pub fn from_launch(argv: &[String]) -> Result<Self> {
        let [program, mode, request, reply] = argv else {
            return Err(Error(errno::EINVAL));
        };
        if program != wire::VIEWER || mode != "--private-viewer" {
            return Err(Error(errno::EACCES));
        }
        let request = wire::End::from_arg(request, true).map_err(Error)?;
        let reply = wire::End::from_arg(reply, false).map_err(Error)?;
        Ok(Self { request, reply })
    }

    fn fetch(self, target: &str) -> Result<String> {
        let Self { request, reply } = self;
        let request_body = FetchRequest {
            method: Method::Get,
            intent: ResourceIntent::Document,
            bypass_cache: false,
            url: String::from(target),
            headers: vec![Header {
                name: String::from("Accept"),
                value: String::from("text/plain"),
            }],
            body: vec![],
        }
        .encode();
        if request_body.len() > wire::REQUEST_LIMIT {
            return Err(Error(errno::EINVAL));
        }
        write_pipe_frame(request.fd() as usize, &request_body)?;
        // A complete explicit request is followed by EOF. There is no reconnect
        // or other route to the worker after either success or failure.
        drop(request);
        let frame = read_pipe_frame(reply.fd() as usize, wire::BODY_LIMIT + 1)?;
        match frame.split_first() {
            Some((&wire::BODY, body)) if !body.is_empty() => {
                let text = core::str::from_utf8(body).map_err(|_| Error(errno::EINVAL))?;
                Ok(String::from(text))
            }
            Some((&wire::UNAVAILABLE, [])) => Err(Error(errno::EOPNOTSUPP)),
            _ => Err(Error(errno::EIO)),
        }
    }
}

pub(super) fn fetch_once(
    channel: &mut Option<Channel>,
    target: &str,
    reload: bool,
) -> (bool, String, String, String) {
    let checked = if target.trim().is_empty() {
        Err("Enter an HTTPS address first.")
    } else if reload || target != wire::URL {
        Err("This private test permits only Fetch for its fixture HTTPS address.")
    } else {
        channel
            .take()
            .ok_or("This private session has already been used.")
            .and_then(|lease| {
                lease
                    .fetch(target)
                    .map_err(|_| "The private HTTPS request did not complete.")
            })
    };
    match checked {
        Ok(body) => (
            true,
            String::from("HTTP 200 (private HTTPS)"),
            String::new(),
            body,
        ),
        Err(message) => (false, String::from(message), String::new(), String::new()),
    }
}
