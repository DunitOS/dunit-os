//! Prepare a bounded static session from the verified System volume
//! before publishing either disk-backed namespace.
use alloc::string::String;

use crate::command::{self, ExecInput, ExecRunError};
use crate::fs::dunitfs::{InstalledProfile, InstalledVolumes};
use crate::process::{self, ProcessExit, ProcessId, ProcessOutputSink};

use super::boot_disk::SystemPartition;
#[path = "installed_session_contract.rs"]
mod contract;
use contract::{verified_dwm_bytes, verified_init_bytes, DWM_PATH, INIT_PATH, MAX_INIT_MAPPED_BYTES};
#[path = "installed_seat_policy.rs"]
mod seat_policy;
use seat_policy::{BoundSeat, SeatSlot};
pub(crate) use seat_policy::SeatUse;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Launch { Terminal, Dwm }

static DWM_SEAT: SeatSlot = SeatSlot::new();

pub(crate) fn seat_allows(pid: Option<u64>, use_kind: SeatUse) -> bool {
    DWM_SEAT.allows(pid, use_kind)
}

const INIT_MODE: &str = "--installed-system-v1";
const DWM_MODE: &str = "--installed-dwm-v1";

pub(crate) struct InstalledSession {
    pid: ProcessId,
    launch: Launch,
    seat: Option<BoundSeat<'static>>,
}

impl Drop for InstalledSession {
    fn drop(&mut self) {
        drop(self.seat.take());
        let _ = process::autoreap_process(self.pid, "installed-session-retired");
    }
}

impl InstalledSession {
    pub(crate) fn run(self, input: &mut impl ExecInput) -> Result<ProcessExit, ExecRunError> {
        let mut line = crate::FmtBuf::new();
        line.push_str(match self.launch {
            Launch::Terminal => "[INSTALLED-SESSION] init path=",
            Launch::Dwm => "[INSTALLED-SESSION] dwm path=",
        });
        line.push_str(match self.launch { Launch::Terminal => INIT_PATH, Launch::Dwm => DWM_PATH });
        line.push_str(" pid=");
        line.push_u64(self.pid.0);
        line.push_str("\r\n");
        crate::serial_write(line.as_str());
        match self.launch {
            Launch::Terminal => command::run_prepared_foreground(self.pid, ProcessOutputSink::Terminal, input),
            Launch::Dwm => {
                let pid = self.pid;
                // Never drain terminal input or paint over the compositor.
                let result = command::run_prepared_foreground(
                    pid, ProcessOutputSink::SerialOnly, &mut command::NoExecInput);
                drop(self);
                let retired = !seat_allows(Some(pid.0), SeatUse::Acquire)
                    && crate::handle::display_owner() == 0
                    && crate::input::read_token(pid.0).is_none();
                crate::serial_write(if retired {
                    "[INSTALLED-DWM] compositor seat retired\r\n"
                } else {
                    "[INSTALLED-DWM] FAIL compositor seat still held\r\n"
                });
                result
            }
        }
    }
}

/// Verify the actual installed boot contract without publishing a namespace,
/// creating a process, or transferring the managed-root capability.
pub(crate) fn verify_protected_candidate(selected: SystemPartition) -> Result<(), &'static str> {
    let mut volumes = InstalledVolumes::load(selected, InstalledProfile::SessionV1)?;
    let root = contract::verified_managed_root(&mut volumes.system)?.ok_or("managed-root-missing")?;
    contract::verified_network_root(&mut volumes.system)?;
    volumes.configure_managed_root(&root).map_err(|_| "managed-root-data")?;
    let image = verified_init_bytes(&mut volumes.system)?;
    crate::elf::StaticProcessImage::validate(&image, MAX_INIT_MAPPED_BYTES)
        .map_err(|_| "session-init-elf")?;
    Ok(())
}

pub(crate) fn activate(selected: SystemPartition, launch: Launch) -> Result<InstalledSession, &'static str> {
    let mut volumes = InstalledVolumes::load(selected, InstalledProfile::SessionV1)?;
    let production=contract::verified_managed_root(&mut volumes.system)?;
    let is_production=production.is_some();
    let network=contract::verified_network_root(&mut volumes.system)?;
    if network&&(!is_production||launch!=Launch::Terminal){
        return Err("network-root-requires-protected-init");
    }
    if is_production && launch!=Launch::Terminal {
        return Err("managed-root-requires-init");
    }
    #[cfg(feature="private-managed-storage-fixture")]
    let managed={
        let fixture=if launch==Launch::Terminal {contract::verified_managed_fixture(&mut volumes.system)?}else{None};
        if is_production && fixture.is_some(){return Err("managed-root-ambiguous");}
        production.or(fixture)
    };
    #[cfg(not(feature="private-managed-storage-fixture"))]
    let managed=production;
    if let Some(ref root)=managed {
        volumes.configure_managed_root(root).map_err(|_|"managed-root-data")?;
    }
    let (path, name, mode, elf_error, create_error, image) = match launch {
        Launch::Terminal => (INIT_PATH, "init", INIT_MODE, "session-init-elf", "session-init-process",
                             verified_init_bytes(&mut volumes.system)?),
        Launch::Dwm => (DWM_PATH, "gui_server", DWM_MODE, "session-dwm-elf", "session-dwm-process",
                        verified_dwm_bytes(&mut volumes.system)?),
    };
    let checked = crate::elf::StaticProcessImage::validate(&image, MAX_INIT_MAPPED_BYTES)
        .map_err(|_| elf_error)?;
    let mut argv = alloc::vec::Vec::new();
    argv.try_reserve_exact(if network{5}else{4}).map_err(|_| "session-init-memory")?;
    argv.push(owned(name)?);
    argv.push(owned(mode)?);
    let pid = process::create_user_process_record(owned(path)?, true, false)
        .map_err(|_| create_error)?;
    let mut session = InstalledSession { pid, launch, seat: None };
    // Empty environment and new-process stdio. No IO, admin or disk grant.
    // The optional sealed network policy gives only the existing owner-bound
    // NetRoot to this suspended immutable protected init, never to its shell.
    if let Some(ref root)=managed {
        volumes.publish_session_prepared(|data| {
            let grant=crate::fs::dunitfs::managed_grant(data).map_err(|_|"managed-root-grant")?;
            use crate::handle::{RIGHT_READ,RIGHT_WRITE,RIGHT_TRANSFER};
            let h=process::with_process_mut(pid,|p|Ok(p.handle_create_file(grant,RIGHT_READ|RIGHT_WRITE|RIGHT_TRANSFER))).map_err(|_|"managed-root-init")?;
            if is_production {
                let mut value=crate::FmtBuf::new();value.push_str("--managed-root=");value.push_str(root);
                argv.push(owned(value.as_str())?);
            }
            let mut value=crate::FmtBuf::new(); value.push_str("--managed-root-handle="); value.push_u64(h as u64);
            argv.push(owned(value.as_str())?);
            if network {
                let handle=process::bootstrap_net_root(pid).map_err(|_|"network-root-grant")?;
                let mut value=crate::FmtBuf::new();value.push_str("--net-root-handle=");value.push_u64(handle as u64);
                argv.push(owned(value.as_str())?);
            }
            checked.prepare(pid,&argv).map_err(|_|elf_error)
        })?;
        drop(image);
        return Ok(session);
    }
    checked.prepare(pid, &argv).map_err(|_| elf_error)?;
    drop(image);
    if launch == Launch::Dwm {
        // This is the only bind site; the identity comes from a suspended
        // process prepared from the selected, sealed System backend above.
        session.seat = Some(DWM_SEAT.bind(pid.0).ok_or("session-dwm-seat")?);
    }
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
