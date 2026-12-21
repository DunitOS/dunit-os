//! Shared constants and ephemeral descriptor ownership for the test-only Viewer.
use crate::{close, process::SpawnAction, syscall3, SYSCALL_FCNTL};

pub const COMPOSITOR: &str = "/system/libexec/net_browser_private_compositor";
pub const VIEWER: &str = "/system/libexec/net_browser_private_viewer";
pub const URL: &str = "https://https.du.net.test/viewer";
pub const BODY_LIMIT: usize = 1024;
pub const REQUEST_LIMIT: usize = 256;
pub const BODY: u8 = 4;
pub const UNAVAILABLE: u8 = 2;
pub const FAILED: u8 = 3;

pub struct End(u32);

impl End {
    pub fn from_arg(value: &str, write: bool) -> Result<Self, isize> {
        let fd: u32 = value.parse().map_err(|_| crate::EINVAL)?;
        let status = syscall3(SYSCALL_FCNTL, fd as usize, 2, 0);
        let direction = if write { 2 } else { 1 };
        if fd < 3 || status < 0 || status & 3 != direction {
            return Err(crate::EBADF);
        }
        let set = syscall3(SYSCALL_FCNTL, fd as usize, 1, 1);
        if set != 0 {
            return Err(set);
        }
        Ok(Self(fd))
    }

    pub fn fd(&self) -> u32 {
        self.0
    }

    pub fn retain(&self) -> SpawnAction {
        SpawnAction::Dup {
            src: self.0,
            dst: self.0,
        }
    }
}

impl Drop for End {
    fn drop(&mut self) {
        let _ = close(self.0 as usize);
    }
}
