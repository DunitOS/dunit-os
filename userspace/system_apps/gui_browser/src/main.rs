//! Sandboxed GUI Response Viewer (`gui_browser`): ordinary GUI rights, zero ambient sockets.
#![no_std]
#![no_main]

extern crate alloc;

#[cfg(not(feature = "private-viewer-fixture"))]
mod readiness;

#[cfg(not(feature = "private-viewer-fixture"))]
use alloc::format;
use alloc::{string::String, vec};
use dunit::{
    args, env, errno, process,
    time::Duration,
    ui::{Component, ComponentWindow, InputOptions, View},
    window::WindowEvent,
    Error, Result,
};
#[cfg(not(feature = "private-viewer-fixture"))]
use dunit::{
    browser::{read_pipe_frame, write_pipe_frame, BrowserClient, FetchOutcome, FetchRequest, Method, ResourceIntent},
    fs,
};
use libdunit as sys;
#[cfg(not(feature = "private-viewer-fixture"))]
use libdunit::process::SpawnAction;
#[cfg(not(feature = "private-viewer-fixture"))]
use readiness::{fetch_once, PipeFailure, Readiness};

const W: u32 = 680;
const H: u32 = 440;
#[cfg(not(feature = "private-viewer-fixture"))]
const MAX_BRIDGE_FRAME: usize = 1024 * 1024;
const STYLE: &str = "\
Column#win { padding: 10; gap: 6; } \
Row#bar { gap: 6; } \
Input#url { padding: 4; font-size: 13; } \
Button#go { padding: 6; font-size: 13; } \
Button#reload { padding: 6; font-size: 13; } \
Text#status { font-size: 12; color: $accent; } \
Text#headers { font-size: 11; } \
Textarea#body { padding: 6; font-size: 12; }";

#[cfg(not(feature = "private-viewer-fixture"))]
fn service_readiness() -> Readiness {
    // The catalog tells us what this image includes. Neither the file nor the
    // endpoint grants rights or proves that the network is up.
    match fs::metadata(readiness::CATALOG) {
        Ok(meta) if meta.file_type == fs::FileType::File && meta.len != 0 => {}
        Err(Error(errno::ENOENT)) => return Readiness::NotIncluded,
        _ => return Readiness::Unknown,
    }
    match fs::read_bounded(dunit::browser::ENDPOINT_PATH, 256) {
        Ok(bytes)
            if core::str::from_utf8(&bytes).ok()
                .and_then(dunit::browser::EndpointInfo::parse).is_some() =>
        {
            Readiness::EndpointPublished
        }
        Err(Error(errno::ENOENT)) => Readiness::NotReady,
        _ => Readiness::Unknown,
    }
}

fn deny_ambient_sockets() -> bool {
    let has_net_root = env::var("DUNIT_NET_ROOT").ok().flatten().is_some();
    let sock_denied = sys::net_socket_open(0, 1, &[]) < 0;
    let grant_denied = sys::net_connect_grant(0, process::id(), 3) < 0;
    let dev_denied = sys::net_device_grant(0, 0, process::id(), sys::RIGHT_READ) < 0;
    let queue_denied = sys::net_queue_open(0, &[]) < 0;
    !has_net_root && sock_denied && grant_denied && dev_denied && queue_denied
}

fn run_renderer_probe() -> Result<()> {
    if !deny_ambient_sockets() {
        let _ = dunit::println!("[BROWSER-RENDERER] FAIL ambient socket allowed");
        return Err(Error(errno::EACCES));
    }
    dunit::println!("[BROWSER-RENDERER] ambient sockets denied OK")
}

#[cfg(not(feature = "private-viewer-fixture"))]
fn run_ipc_bridge() -> Result<()> {
    if !deny_ambient_sockets() {
        return Err(Error(errno::EACCES));
    }
    let req_fd = env::var("BROWSER_REQ_FD")?
        .and_then(|s| s.parse::<usize>().ok())
        .ok_or(Error(errno::EINVAL))?;
    let resp_fd = env::var("BROWSER_RESP_FD")?
        .and_then(|s| s.parse::<usize>().ok())
        .ok_or(Error(errno::EINVAL))?;
    let mut client = BrowserClient::new();
    let _ = client.wait_ready(Duration::from_secs(20));

    while let Ok(frame) = read_pipe_frame(req_fd, 64 * 1024) {
        let Ok(req) = FetchRequest::decode(&frame) else {
            let _ = write_pipe_frame(resp_fd, b"ERR\ninvalid request\n");
            continue;
        };
        if client.current_endpoint().is_none() {
            let _ = client.wait_ready(Duration::from_secs(10));
        }
        let encoded = 'encode: {
            match client.fetch(&req, Duration::from_secs(15)) {
            Ok(FetchOutcome::Ok(ok)) => {
                let hdr_summary = ok
                    .payload
                    .headers
                    .iter()
                    .take(4)
                    .map(|h| format!("{}: {}", h.name, h.value))
                    .collect::<alloc::vec::Vec<_>>()
                    .join(" | ");
                let body_str = core::str::from_utf8(&ok.payload.body).unwrap_or("<binary response>");
                let cache_tag = if ok.meta.flags & dunit::browser::FLAG_CACHE_HIT != 0 {
                    "HIT"
                } else {
                    "MISS"
                };
                format!(
                    "OK\nHTTP {} {} | {} | cache={} pid={} gen={} cookies={}\n{}\n{}",
                    ok.payload.status,
                    ok.payload.final_url,
                    ok.payload.tls_info,
                    cache_tag,
                    ok.meta.service_pid,
                    ok.meta.generation,
                    ok.meta.cookie_count,
                    hdr_summary,
                    body_str
                )
            }
            Ok(FetchOutcome::Remote(err)) => format!(
                "ERR\nBlocked/Error {}: {} (pid={} gen={})\n\n{}",
                err.code, err.meta.summary, err.meta.service_pid, err.meta.generation, err.meta.summary
            ),
            Err(err) => {
                if let Some(ep) = client.current_endpoint() {
                    if client.wait_restart(ep.pid, Duration::from_secs(5)).is_ok() {
                        if let Ok(FetchOutcome::Ok(ok)) = client.fetch(&req, Duration::from_secs(15)) {
                            let hdr_summary = ok
                                .payload
                                .headers
                                .iter()
                                .take(4)
                                .map(|h| format!("{}: {}", h.name, h.value))
                                .collect::<alloc::vec::Vec<_>>()
                                .join(" | ");
                            let body_str = core::str::from_utf8(&ok.payload.body).unwrap_or("<binary response>");
                            let cache_tag = if ok.meta.flags & dunit::browser::FLAG_CACHE_HIT != 0 {
                                "HIT"
                            } else {
                                "MISS"
                            };
                            break 'encode format!(
                                "OK\nHTTP {} {} | {} | cache={} pid={} gen={} cookies={}\n{}\n{}",
                                ok.payload.status,
                                ok.payload.final_url,
                                ok.payload.tls_info,
                                cache_tag,
                                ok.meta.service_pid,
                                ok.meta.generation,
                                ok.meta.cookie_count,
                                hdr_summary,
                                body_str
                            );
                        }
                    }
                }
                format!("ERR\nbrowser_netd IPC error: {:?}\n\nService unreachable", err)
            }
        }
        };
        if write_pipe_frame(resp_fd, encoded.as_bytes()).is_err() {
            break;
        }
    }
    Ok(())
}

#[cfg(not(feature = "private-viewer-fixture"))]
struct BridgeChannel {
    req_w: usize,
    resp_r: usize,
    child: dunit::process::Child,
}

#[cfg(not(feature = "private-viewer-fixture"))]
impl BridgeChannel {
    fn spawn() -> Result<Self> {
        let mut req_pipe = [0u32; 2];
        let mut resp_pipe = [0u32; 2];
        if sys::pipe(&mut req_pipe, 0) < 0 {
            return Err(Error(errno::EIO));
        }
        if sys::pipe(&mut resp_pipe, 0) < 0 {
            let _ = sys::close(req_pipe[0] as usize);
            let _ = sys::close(req_pipe[1] as usize);
            return Err(Error(errno::EIO));
        }
        let req_env = format!("BROWSER_REQ_FD={}", req_pipe[0]);
        let resp_env = format!("BROWSER_RESP_FD={}", resp_pipe[1]);
        let child = match dunit::process::Child::spawn_with_actions(
            "/app/gui_browser",
            &["/app/gui_browser", "--ipc-bridge"],
            &[&req_env, &resp_env],
            &[SpawnAction::Close(req_pipe[1]), SpawnAction::Close(resp_pipe[0])],
        ) {
            Ok(c) => c,
            Err(err) => {
                let _ = sys::close(req_pipe[0] as usize);
                let _ = sys::close(resp_pipe[1] as usize);
                let _ = sys::close(req_pipe[1] as usize);
                let _ = sys::close(resp_pipe[0] as usize);
                return Err(err);
            }
        };
        let _ = sys::close(req_pipe[0] as usize);
        let _ = sys::close(resp_pipe[1] as usize);
        Ok(Self {
            req_w: req_pipe[1] as usize,
            resp_r: resp_pipe[0] as usize,
            child,
        })
    }

    fn fetch(
        &self,
        url: &str,
        bypass_cache: bool,
    ) -> core::result::Result<(bool, String, String, String), PipeFailure> {
        let req = FetchRequest {
            method: Method::Get,
            intent: ResourceIntent::Document,
            bypass_cache,
            url: String::from(url),
            headers: vec![dunit::browser::Header {
                name: String::from("Accept"),
                value: String::from("text/plain, text/html"),
            }],
            body: vec![],
        };
        write_pipe_frame(self.req_w, &req.encode()).map_err(|Error(code)| match code {
            errno::EPIPE => PipeFailure::Closed,
            _ => PipeFailure::Send,
        })?;
        let raw = read_pipe_frame(self.resp_r, MAX_BRIDGE_FRAME)
            .map_err(|Error(code)| match code {
                errno::EPIPE => PipeFailure::Closed,
                errno::EINVAL => PipeFailure::InvalidFrame,
                _ => PipeFailure::Receive,
            })?;
        let text = core::str::from_utf8(&raw).unwrap_or("ERR\ninvalid utf-8\n\n");
        let mut lines = text.splitn(4, '\n');
        let tag = lines.next().unwrap_or("ERR");
        let status = lines.next().unwrap_or("unknown");
        let headers = lines.next().unwrap_or("");
        let body = lines.next().unwrap_or("");
        Ok((tag == "OK", String::from(status), String::from(headers), String::from(body)))
    }
}

#[cfg(not(feature = "private-viewer-fixture"))]
impl Drop for BridgeChannel {
    fn drop(&mut self) {
        let _ = sys::close(self.req_w);
        let _ = sys::close(self.resp_r);
        let _ = self.child.terminate_and_wait();
    }
}

struct BrowserViewer {
    url: String,
    status: String,
    headers: String,
    body: String,
    pending_fetch: Option<(String, bool)>,
}

#[derive(Clone)]
enum Msg {
    UrlChanged(String),
    Noop,
    Fetch,
    Reload,
    Loaded {
        status: String,
        headers: String,
        body: String,
    },
}

fn body_noop(_: String) -> Msg {
    Msg::Noop
}

impl Component for BrowserViewer {
    type Message = Msg;

    fn update(&mut self, message: Msg) {
        match message {
            Msg::UrlChanged(v) => self.url = v,
            Msg::Noop => {}
            Msg::Fetch => self.pending_fetch = Some((self.url.clone(), false)),
            Msg::Reload => self.pending_fetch = Some((self.url.clone(), true)),
            Msg::Loaded {
                status,
                headers,
                body,
            } => {
                self.pending_fetch = None;
                self.status = status;
                self.headers = headers;
                self.body = body;
            }
        }
    }

    fn view(&self) -> View<Msg> {
        View::column(
            "win",
            vec![
                View::row(
                    "bar",
                    vec![
                        View::input("url", "URL", &self.url, Msg::UrlChanged, InputOptions::default())
                            .on_submit(Msg::Fetch),
                        View::button("go", "Fetch", Msg::Fetch),
                        View::button("reload", "Reload", Msg::Reload),
                    ],
                ),
                View::text("status", &self.status),
                View::text("headers", &self.headers),
                View::text_area(
                    "body",
                    "Response Body",
                    &self.body,
                    body_noop,
                    InputOptions::default(),
                ),
            ],
        )
    }
}

#[cfg(feature = "private-viewer-fixture")]
mod private_viewer;

#[dunit::main]
fn main() -> Result<()> {
    let argv = args::args()?;
    if argv.iter().any(|a| a == "--renderer-probe") {
        return run_renderer_probe();
    }
    #[cfg(not(feature = "private-viewer-fixture"))]
    if argv.iter().any(|a| a == "--ipc-bridge") {
        return run_ipc_bridge();
    }

    if !deny_ambient_sockets() {
        dunit::println!("[GUI-BROWSER] FAIL ambient socket allowed")?;
        return Err(Error(errno::EACCES));
    }

    #[cfg(feature = "private-viewer-fixture")]
    let mut channel = Some(private_viewer::Channel::from_launch(&argv)?);
    #[cfg(feature = "private-viewer-fixture")]
    let probe_path = libdunit::private_viewer_fixture::VIEWER;
    #[cfg(not(feature = "private-viewer-fixture"))]
    let probe_path = "/app/gui_browser";
    let mut probe = process::Child::spawn_with_env(probe_path, &[probe_path, "--renderer-probe"], &[])?;
    if !probe.wait()?.success() {
        dunit::println!("[GUI-BROWSER] FAIL renderer probe")?;
        return Err(Error(errno::EIO));
    }

    #[cfg(not(feature = "private-viewer-fixture"))]
    let (open, status, label) = {
        let launch = service_readiness();
        let open = readiness::initial_url(argv.get(1..).unwrap_or_default())
            .filter(|_| launch.can_fetch(true));
        (open, launch.message(), launch.launch_label())
    };
    #[cfg(feature = "private-viewer-fixture")]
    let (open, status, label) = (None::<&str>, "Enter an HTTPS address, then choose Fetch.", "private-session");
    let startup_fetch = open.is_some();
    #[cfg(not(feature = "private-viewer-fixture"))]
    let mut startup_fetch = startup_fetch;
    let mut ui = ComponentWindow::open_themed_with_style(
        W,
        H,
        BrowserViewer {
            url: String::from(open.unwrap_or_default()),
            status: String::from(status),
            headers: String::new(),
            body: String::new(),
            pending_fetch: open.map(|address| (String::from(address), false)),
        },
        STYLE,
    )?;
    dunit::println!(
        "[GUI-BROWSER] surface presented OK state={} startup_request={}",
        label,
        u8::from(startup_fetch)
    )?;

    // No bridge, service wait or fetch before the first frame. The usual
    // release launch has no queued request at all.
    #[cfg(not(feature = "private-viewer-fixture"))]
    let mut bridge = None;
    loop {
        if let Some(WindowEvent::CloseRequested) = ui.next_event(Duration::from_millis(60))? {
            break;
        }
        let Some((target, bypass)) = ui.component().pending_fetch.clone() else { continue };
        #[cfg(not(feature = "private-viewer-fixture"))]
        let explicit_startup = core::mem::take(&mut startup_fetch);
        #[cfg(not(feature = "private-viewer-fixture"))]
        let state = service_readiness();
        #[cfg(not(feature = "private-viewer-fixture"))]
        let response = if !state.can_fetch(explicit_startup) {
            (false, String::from(state.message()), String::new(), String::new())
        } else if target.trim().is_empty() {
            (false, String::from("Enter an HTTPS address first."), String::new(), String::new())
        } else {
            fetch_once(
                &mut bridge,
                || BridgeChannel::spawn().ok(),
                |transport| transport.fetch(&target, bypass),
            ).unwrap_or_else(|err| {
                (false, String::from(err.message()), String::new(), String::new())
            })
        };
        #[cfg(feature = "private-viewer-fixture")]
        let response = private_viewer::fetch_once(&mut channel, &target, bypass);
        let (ok, status, headers, body) = response;
        ui.update(Msg::Loaded { status, headers, body })?;
        #[cfg(not(feature = "private-viewer-fixture"))]
        if explicit_startup && ok {
            dunit::println!("[GUI-BROWSER] HTTPS shared-buffer response rendered")?;
        }
        #[cfg(feature = "private-viewer-fixture")]
        if ok {
            dunit::println!("[PRIVATE-VIEWER] verified HTTP 200 body committed")?;
        }
    }
    ui.close()?;
    dunit::println!("[GUI-BROWSER] close OK")
}
