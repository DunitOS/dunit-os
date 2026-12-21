//! Single test-only lease owned by the real compositor's input/child lifecycle.
use alloc::format;
use libdunit::{
    self as sys,
    private_viewer_fixture::{End, COMPOSITOR, VIEWER},
    WaitStatus,
};

pub(super) struct Lease {
    ends: Option<(End, End)>,
    reaped: Option<End>,
    viewer_pid: Option<u32>,
}

impl Lease {
    pub fn from_launch() -> Result<Self, isize> {
        if sys::argc() != 5
            || sys::arg(0) != Some(COMPOSITOR)
            || sys::arg(1) != Some("--private-viewer")
        {
            return Err(sys::EINVAL);
        }
        let case = sys::read_to_string("/system/boot-services/browser-private-fixture.case")?;
        if !matches!(case.as_str(), "viewer-fetch\n" | "viewer-close\n")
            || sys::getenv("DUNIT_NET_ROOT").is_some()
        {
            return Err(sys::EACCES);
        }
        let [request, response, done] = [2, 3, 4].map(|index| sys::arg(index).unwrap());
        let numbers = [request, response, done].map(|value| value.parse::<u32>().ok());
        if numbers.contains(&None)
            || numbers[0] == numbers[1]
            || numbers[0] == numbers[2]
            || numbers[1] == numbers[2]
        {
            return Err(sys::EINVAL);
        }
        Ok(Self {
            ends: Some((
                End::from_arg(request, true)?,
                End::from_arg(response, false)?,
            )),
            reaped: Some(End::from_arg(done, true)?),
            viewer_pid: None,
        })
    }

    pub fn matches(&self, entry: &super::settings::AppEntry) -> bool {
        self.ends.is_some()
            && super::private_viewer_catalog::matches(entry, sys::process::resolve_program)
    }

    pub fn spawn(&mut self) -> isize {
        let Some((request, response)) = self.ends.take() else {
            return sys::EBADF;
        };
        let request_arg = format!("{}", request.fd());
        let response_arg = format!("{}", response.fd());
        let pid = sys::process::spawn_with_fixture_env(
            VIEWER,
            &[VIEWER, "--private-viewer", &request_arg, &response_arg],
            &["DUNIT_APP_ID=gui_browser"],
            &[request.retain(), response.retain()],
        );
        // Parent copies close here even on a failed launch; never hand it out again.
        if pid > 0 {
            self.viewer_pid = Some(pid as u32);
            sys::println(&format!("[PRIVATE-VIEWER] authorized launch pid={pid}"));
        }
        pid
    }

    pub fn reaped(&mut self, pid: u32, status: &WaitStatus) {
        if self.viewer_pid != Some(pid) {
            return;
        }
        self.viewer_pid = None;
        let Some(end) = self.reaped.take() else {
            return;
        };
        let ok = status.exited() && status.code == 0;
        let mut receipt = [0; 5];
        receipt[..4].copy_from_slice(&pid.to_le_bytes());
        receipt[4] = u8::from(ok);
        if sys::write(end.fd() as usize, &receipt) == receipt.len() as isize && ok {
            sys::println(&format!(
                "[PRIVATE-VIEWER] authorized child reaped pid={pid} code=0"
            ));
        } else {
            sys::println("[PRIVATE-VIEWER] FAIL child or reap receipt");
        }
    }
}
