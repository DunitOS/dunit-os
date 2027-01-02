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
const DWM_INIT_MODE: &str = "--installed-dwm-supervisor-v1";

pub(crate) struct InstalledSession {
    pid: ProcessId,
    launch: Launch,
    seat: Option<BoundSeat<'static>>,
    child: Option<ProcessId>,
    started: bool,
    retired: bool,
}

impl Drop for InstalledSession {
    fn drop(&mut self) { let _ = self.retire(); }
}

/// The ordinary process stop/finalization path is authoritative. Never reap
/// an entered task or report a released seat before verified retirement.
fn stop_and_reap(pid: ProcessId) -> bool {
    if !process::process_exists(pid) { return true; }
    let _ = process::kill_process(pid, 3);
    let deadline=crate::clock::monotonic_ns().saturating_add(5_000_000_000);
    loop {
        if !process::process_exists(pid) { return true; }
        if process::foreground_has_exited(pid) {
            return process::autoreap_process(pid, "installed-dwm-supervision-retired").is_ok();
        }
        if crate::clock::monotonic_ns() >= deadline { return false; }
        crate::interrupts::service_deferred();
        core::hint::spin_loop();
    }
}

impl InstalledSession {
    fn retire(&mut self) -> bool {
        if self.retired { return true; }
        self.retired=true;
        // Revoke seat eligibility even if a remote execution/cleanup fence
        // has not yet retired the old actual display or input handle.
        drop(self.seat.take());
        if let Some(child)=self.child {
            if !self.started {
                let c=process::autoreap_process(child,"installed-dwm-prepare-rollback");
                let p=process::autoreap_process(self.pid,"installed-init-prepare-rollback");
                return c.is_ok() && p.is_ok();
            }
            // Stop the only root holder first. Its ordinary netd/fetcher
            // children cannot be left with delegated grants after a fault.
            // No general kill privilege or public process-tree API is added.
            let mut ok=stop_and_reap(self.pid);
            let children=process::get_process_snapshots();
            for record in children.iter().filter(|r| r.parent==Some(self.pid)) {
                ok &= stop_and_reap(record.pid);
            }
            ok &= stop_and_reap(child);
            crate::serial_write(if ok { "[INSTALLED-DWM] supervised children retired\r\n" }
                else { "[INSTALLED-DWM] FAIL supervised retirement uncertain\r\n" });
            return ok;
        }
        let _ = process::autoreap_process(self.pid, "installed-session-retired");
        true
    }

    pub(crate) fn run(mut self, input: &mut impl ExecInput) -> Result<ProcessExit, ExecRunError> {
        let mut line = crate::FmtBuf::new();
        line.push_str(match (self.launch,self.child) {
            (Launch::Terminal,_) => "[INSTALLED-SESSION] init path=",
            (Launch::Dwm,Some(_)) => "[INSTALLED-SESSION] supervised dwm init path=",
            (Launch::Dwm,None) => "[INSTALLED-SESSION] dwm path=",
        });
        line.push_str(if self.launch==Launch::Terminal || self.child.is_some(){INIT_PATH}else{DWM_PATH});
        line.push_str(" pid=");
        line.push_u64(self.pid.0);
        if let Some(child)=self.child { line.push_str(" child=");line.push_u64(child.0); }
        line.push_str("\r\n");
        crate::serial_write(line.as_str());
        match self.launch {
            Launch::Terminal => command::run_prepared_foreground(self.pid, ProcessOutputSink::Terminal, input),
            Launch::Dwm => {
                let compositor=self.child.unwrap_or(self.pid);
                // Never drain terminal input or paint over the compositor.
                let result = if let Some(child)=self.child {
                    self.started=true;
                    command::run_prepared_installed_pair(self.pid,child)
                } else {
                    command::run_prepared_foreground(self.pid, ProcessOutputSink::SerialOnly, &mut command::NoExecInput)
                };
                let clean=self.retire();
                let retired = clean && !seat_allows(Some(compositor.0), SeatUse::Acquire)
                    && crate::handle::display_owner() == 0
                    && crate::input::read_token(compositor.0).is_none();
                crate::serial_write(if retired {
                    "[INSTALLED-DWM] compositor seat retired\r\n"
                } else {
                    "[INSTALLED-DWM] FAIL compositor seat still held\r\n"
                });
                if self.child.is_some() && !retired { Err(ExecRunError::ElfLaunch) } else { result }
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
    if contract::has_dwm_layout(&mut volumes.system)? {
        let dwm=verified_dwm_bytes(&mut volumes.system)?;
        crate::elf::StaticProcessImage::validate(&dwm,MAX_INIT_MAPPED_BYTES)
            .map_err(|_|"session-dwm-elf")?;
    }
    Ok(())
}

pub(crate) fn activate(selected: SystemPartition, launch: Launch) -> Result<InstalledSession, &'static str> {
    let mut volumes = InstalledVolumes::load(selected, InstalledProfile::SessionV1)?;
    let production=contract::verified_managed_root(&mut volumes.system)?;
    let is_production=production.is_some();
    let network=contract::verified_network_root(&mut volumes.system)?;
    if network&&!is_production{
        return Err("network-root-requires-protected-init");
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
    if launch==Launch::Dwm && is_production {
        return prepare_supervised_dwm(volumes,managed.as_deref().ok_or("managed-root-missing")?,network);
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
    let mut session = InstalledSession { pid, launch, seat: None, child: None, started: false, retired: false };
    // Empty environment and new-process stdio. No IO, admin or disk grant.
    // The optional sealed network policy gives only the existing owner-bound
    // NetRoot to this suspended immutable protected init, never to its shell.
    if let Some(ref root)=managed {
        volumes.publish_session_prepared(|data| {
            append_managed_grants(data,pid,root,is_production,network,&mut argv)?;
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

/// Existing sealed managed and network grants, never inherited by the
/// compositor. Terminal mode keeps its exact existing argument contract.
fn append_managed_grants(
    data: &alloc::sync::Arc<crate::sync::SpinLock<crate::fs::dunitfs::DunitFs>>,
    pid: ProcessId, root: &str, production: bool, network: bool,
    argv: &mut alloc::vec::Vec<String>,
) -> Result<(), &'static str> {
    let grant=crate::fs::dunitfs::managed_grant(data).map_err(|_|"managed-root-grant")?;
    use crate::handle::{RIGHT_READ,RIGHT_WRITE,RIGHT_TRANSFER};
    let h=process::with_process_mut(pid,|p|Ok(p.handle_create_file(grant,RIGHT_READ|RIGHT_WRITE|RIGHT_TRANSFER)))
        .map_err(|_|"managed-root-init")?;
    if production {
        let mut value=crate::FmtBuf::new();value.push_str("--managed-root=");value.push_str(root);
        argv.push(owned(value.as_str())?);
    }
    let mut value=crate::FmtBuf::new();value.push_str("--managed-root-handle=");value.push_u64(h as u64);
    argv.push(owned(value.as_str())?);
    if network {
        let handle=process::bootstrap_net_root(pid).map_err(|_|"network-root-grant")?;
        let mut value=crate::FmtBuf::new();value.push_str("--net-root-handle=");value.push_u64(handle as u64);
        argv.push(owned(value.as_str())?);
    }
    Ok(())
}

fn prepare_supervised_dwm(mut volumes: InstalledVolumes, root: &str, network: bool) -> Result<InstalledSession,&'static str> {
    // Read both exact bounded ELF images only from the same verified System.
    let init=verified_init_bytes(&mut volumes.system)?;
    let gui=verified_dwm_bytes(&mut volumes.system)?;
    let checked_init=crate::elf::StaticProcessImage::validate(&init,MAX_INIT_MAPPED_BYTES).map_err(|_|"session-init-elf")?;
    let checked_gui=crate::elf::StaticProcessImage::validate(&gui,MAX_INIT_MAPPED_BYTES).map_err(|_|"session-dwm-elf")?;
    let mut argv=alloc::vec::Vec::new();
    argv.try_reserve_exact(if network{6}else{5}).map_err(|_|"session-init-memory")?;
    argv.push(owned("init")?);argv.push(owned(DWM_INIT_MODE)?);
    let mut child_argv=alloc::vec::Vec::new();
    // The newly supported protected profile is the actual full desktop,
    // not the old compact document. Keep the existing compact flag solely
    // on the unmanaged legacy branch above; seat eligibility is unchanged.
    child_argv.try_reserve_exact(1).map_err(|_|"session-dwm-memory")?;
    child_argv.push(owned("gui_server")?);
    let pid=process::create_user_process_record(owned(INIT_PATH)?,true,false).map_err(|_|"session-init-process")?;
    let mut session=InstalledSession{pid,launch:Launch::Dwm,seat:None,child:None,started:false,retired:false};
    let child=process::create_installed_boot_child(pid,owned(DWM_PATH)?).map_err(|_|"session-dwm-process")?;
    session.child=Some(child);
    let child_wire=u32::try_from(child.0).map_err(|_|"session-dwm-child-id")?;
    checked_gui.prepare(child,&child_argv).map_err(|_|"session-dwm-elf")?;
    // Eligibility is the exact sealed prepared child, never the init parent.
    session.seat=Some(DWM_SEAT.bind(child.0).ok_or("session-dwm-seat")?);
    volumes.publish_session_prepared(|data| {
        append_managed_grants(data,pid,root,true,network,&mut argv)?;
        let mut value=crate::FmtBuf::new();value.push_str("--dwm-child-pid=");value.push_u64(u64::from(child_wire));
        argv.push(owned(value.as_str())?);
        checked_init.prepare(pid,&argv).map_err(|_|"session-init-elf")
    })?;
    // No ready queue entries until the successful namespace publication has
    // returned and the foreground runner atomically admits both contexts.
    Ok(session)
}

fn owned(value: &str) -> Result<String, &'static str> {
    let mut owned = String::new();
    owned.try_reserve_exact(value.len()).map_err(|_| "session-init-memory")?;
    owned.push_str(value);
    Ok(owned)
}
