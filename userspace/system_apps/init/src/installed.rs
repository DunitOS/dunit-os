use alloc::format;
use core::sync::atomic::{AtomicBool, Ordering};
use dunit::{fs, io::Read, process::{self, Child}, time::{self, Duration}};

use crate::installed_policy::{self as policy, Data, FailureKind, Kind, NewEntry, Provisioned};

pub(crate) static ACTIVE: AtomicBool = AtomicBool::new(false);
const MAX_SHELL_RESTARTS: usize = 2;

struct MountedData;

fn new_entry(result: isize) -> Result<NewEntry, isize> {
    match result {
        0 => Ok(NewEntry::Created),
        libdunit::EEXIST => Ok(NewEntry::Exists),
        result if result < 0 => Err(result),
        _ => Err(libdunit::EIO),
    }
}

impl Data for MountedData {
    fn kind(&mut self, path: &str) -> Result<Option<Kind>, isize> {
        match fs::metadata(path) {
            Ok(meta) => Ok(Some(match meta.file_type {
                fs::FileType::File => Kind::File,
                fs::FileType::Directory => Kind::Directory,
                fs::FileType::Device => Kind::Other,
            })),
            Err(error) if error.raw_os_error() == libdunit::ENOENT => Ok(None),
            Err(error) => Err(error.raw_os_error()),
        }
    }

    fn mkdir(&mut self, path: &str) -> Result<NewEntry, isize> {
        new_entry(libdunit::mkdir(path))
    }

    fn matches(&mut self, path: &str, data: &[u8], sync: bool) -> Result<bool, isize> {
        let mut file = fs::File::open(path).map_err(dunit::Error::raw_os_error)?;
        let stat = file.metadata().map_err(dunit::Error::raw_os_error)?;
        if stat.file_type != fs::FileType::File || stat.len != data.len() as u64 {
            return Ok(false);
        }
        // Check the whole file plus EOF using the same description, without
        // allocating or accepting a short prefix as proof of completion.
        let mut bytes = [0; 64];
        let limit = data.len().checked_add(1).filter(|n| *n <= bytes.len())
            .ok_or(libdunit::EFBIG)?;
        let mut done = 0;
        while done < limit {
            let count = file.read(&mut bytes[done..limit]).map_err(dunit::Error::raw_os_error)?;
            if count == 0 {
                break;
            }
            done += count;
        }
        let exact = &bytes[..done] == data;
        if exact && sync {
            file.sync_all().map_err(dunit::Error::raw_os_error)?;
        }
        Ok(exact)
    }

    fn create_synced(&mut self, path: &str, mut data: &[u8]) -> Result<NewEntry, isize> {
        // EXCL=32 is an existing native open flag (abi/README.md). The SDK's
        // OpenOptions does not expose it; stay on the safe libdunit wrappers.
        const OPEN_EXCL: usize = 1 << 5;
        let fd = libdunit::open(path, libdunit::OPEN_WRITE | libdunit::OPEN_CREATE | OPEN_EXCL);
        if fd == libdunit::EEXIST {
            return Ok(NewEntry::Exists);
        }
        if fd < 0 {
            return Err(fd);
        }
        let fd = fd as usize;
        let write_and_sync = (|| {
            while !data.is_empty() {
                let count = libdunit::write(fd, data);
                if count < 0 {
                    return Err(count);
                }
                if count == 0 || count as usize > data.len() {
                    return Err(libdunit::EIO);
                }
                data = &data[count as usize..];
            }
            let result = libdunit::fsync(fd);
            if result == 0 { Ok(()) } else if result < 0 { Err(result) } else { Err(libdunit::EIO) }
        })();
        let close = libdunit::close(fd);
        write_and_sync?;
        if close < 0 {
            return Err(close);
        }
        Ok(NewEntry::Created)
    }

    fn rename_new(&mut self, old: &str, new: &str) -> Result<NewEntry, isize> {
        new_entry(libdunit::rename(old, new))
    }
}

fn log(body: &str) {
    super::emit(&format!("installed-system-v1: {body}"));
}

fn run_provisioning() {
    match policy::provision(&mut MountedData) {
        Ok(Provisioned::Complete) => log("provisioning complete"),
        Ok(Provisioned::AlreadyComplete) => log("provisioning already complete"),
        Ok(Provisioned::Repaired) => log("provisioning restored missing defaults"),
        Err(failure) => {
            let reason = match failure.kind {
                FailureKind::PathCollision => "reason=path-collision".into(),
                FailureKind::InvalidMarker => "reason=invalid-marker".into(),
                FailureKind::NoStagingName => "reason=staging-names-occupied".into(),
                FailureKind::Io(errno) => format!("errno={errno}"),
            };
            log(&format!("provisioning failed path={} {reason}", failure.path));
        }
    }
}

pub(crate) fn run() -> ! {
    ACTIVE.store(true, Ordering::Relaxed);
    if libdunit::arg(0) != Some("init") {
        log("invalid init arguments");
        process::exit(2);
    }
    log("start");
    match fs::read_bounded(policy::TERMINAL_MANIFEST, policy::MANIFEST_LIMIT) {
        Ok(bytes) if policy::valid_terminal_manifest(&bytes) => log("terminal manifest loaded"),
        Ok(_) => {
            log("invalid terminal manifest");
            process::exit(2);
        }
        Err(error) => {
            log(&format!("terminal manifest unavailable errno={}", error.raw_os_error()));
            process::exit(2);
        }
    }

    // Keep an unprivileged shell available even when Data is full or does
    // not match the provisioning schema. A config marker conveys no authority.
    let broker=match crate::pbc_dispatch::from_boot(){
        Ok(value)=>value,
        Err(error)=>{log(error);process::exit(2)}
    };
    run_provisioning();
    if let Some(broker)=broker{broker.run();}
    for restart in 0..=MAX_SHELL_RESTARTS {
        let mut child = match Child::spawn_with_env(policy::SHELL, &["dsh"], policy::SHELL_ENV) {
            Ok(child) => child,
            Err(error) => {
                log(&format!("terminal spawn failed errno={}", error.raw_os_error()));
                process::exit(3);
            }
        };
        log(&format!("terminal spawned pid={}", child.id()));
        match child.wait() {
            Ok(status) if status.success() => {
                log("terminal exited cleanly");
                process::exit(0);
            }
            Ok(status) if status.fault_kind().is_some() => log("terminal faulted"),
            Ok(status) => log(&format!("terminal failed code={}", status.raw_code())),
            Err(error) => {
                log(&format!("terminal wait failed errno={}", error.raw_os_error()));
                let _ = child.terminate_and_wait();
                process::exit(3);
            }
        }
        if restart != MAX_SHELL_RESTARTS {
            log("restarting terminal after failure");
            let _ = time::sleep(Duration::from_millis(40));
        }
    }
    log("terminal restart budget exhausted");
    process::exit(3);
}
