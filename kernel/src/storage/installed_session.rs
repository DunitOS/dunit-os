//! Prepare an unprivileged static session from the verified System volume
//! before publishing either disk-backed namespace.
use alloc::string::String;

use crate::command::{self, ExecInput, ExecRunError};
use crate::fs::dunitfs::{InstalledProfile, InstalledVolumes};
use crate::process::{self, ProcessExit, ProcessId, ProcessOutputSink};

use super::boot_disk::SystemPartition;
#[path = "installed_session_contract.rs"]
mod contract;
use contract::{verified_init_bytes, INIT_PATH, MAX_INIT_MAPPED_BYTES};

const INIT_MODE: &str = "--installed-system-v1";

pub(crate) struct InstalledSession {
    pid: ProcessId,
}

impl Drop for InstalledSession {
    fn drop(&mut self) {
        let _ = process::autoreap_process(self.pid, "installed-session-retired");
    }
}

impl InstalledSession {
    pub(crate) fn run(self, input: &mut impl ExecInput) -> Result<ProcessExit, ExecRunError> {
        let mut line = crate::FmtBuf::new();
        line.push_str("[INSTALLED-SESSION] init path=");
        line.push_str(INIT_PATH);
        line.push_str(" pid=");
        line.push_u64(self.pid.0);
        line.push_str("\r\n");
        crate::serial_write(line.as_str());
        command::run_prepared_foreground(self.pid, ProcessOutputSink::Terminal, input)
    }
}

pub(crate) fn activate(selected: SystemPartition) -> Result<InstalledSession, &'static str> {
    let mut volumes = InstalledVolumes::load(selected, InstalledProfile::SessionV1)?;
    let image = verified_init_bytes(&mut volumes.system)?;
    let checked = crate::elf::StaticProcessImage::validate(&image, MAX_INIT_MAPPED_BYTES)
        .map_err(|_| "session-init-elf")?;
    let mut argv = alloc::vec::Vec::new();
    argv.try_reserve_exact(2).map_err(|_| "session-init-memory")?;
    argv.push(owned("init")?);
    argv.push(owned(INIT_MODE)?);
    let pid = process::create_user_process_record(owned(INIT_PATH)?, true, false)
        .map_err(|_| "session-init-process")?;
    let session = InstalledSession { pid };
    // Empty environment and only new-process stdio. In particular there is
    // no archive supervisor call, bootstrap NetRoot, IO or display grant.
    checked.prepare(pid, &argv).map_err(|_| "session-init-elf")?;
    drop(image);
    // If any earlier step (or the atomic VFS planning) fails, the guard
    // reaps the prepared, never-runnable process; archive stays selected.
    volumes.publish_session()?;
    Ok(session)
}

fn owned(value: &str) -> Result<String, &'static str> {
    let mut owned = String::new();
    owned.try_reserve_exact(value.len()).map_err(|_| "session-init-memory")?;
    owned.push_str(value);
    Ok(owned)
}
