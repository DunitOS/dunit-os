//! Installed System v1 policy, independent of the legacy desktop supervisor.

use alloc::format;

pub(crate) const ARG: &str = "--installed-system-v1";
/// The protected full desktop's kernel-prepared child's PID suffix is not
/// an authorization by itself; the existing wait() owns child verification.
pub(crate) fn parse_dwm_child(argc:usize, arg0:Option<&str>, last:Option<&str>, own:u32)->Option<(usize,u32)> {
    if arg0!=Some("init") || !matches!(argc,5|6) {return None;}
    let value=last?.strip_prefix("--dwm-child-pid=")?;
    if value.is_empty() || value.starts_with('0') || !value.bytes().all(|b|b.is_ascii_digit()) {return None;}
    let child=value.parse::<u32>().ok()?;
    (child!=0 && child!=own).then_some((argc-1,child))
}

pub(crate) const TERMINAL_MANIFEST: &str = "/system/services/terminal.toml";
pub(crate) const MANIFEST_LIMIT: usize = 1024;
pub(crate) const SHELL: &str = "/system/bin/dsh";
pub(crate) const SHELL_ENV: &[&str] = &[
    "PATH=/system/bin:/apps/calc/bin:/apps/dufetch/bin",
    "HOME=/users/1000/home",
];

/// This profile has exactly one fixed, local service. Unknown keys (including
/// boot authority, executable overrides and additional services) are errors.
pub(crate) fn valid_terminal_manifest(bytes: &[u8]) -> bool {
    if bytes.len() > MANIFEST_LIMIT {
        return false;
    }
    let Ok(text) = core::str::from_utf8(bytes) else { return false };
    let mut fields = 0;
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else { return false };
        let Some(value) = value.trim().strip_prefix('"').and_then(|value| value.strip_suffix('"')) else {
            return false;
        };
        let bit = match (key.trim(), value) {
            ("name", "terminal") => 1,
            ("exec", SHELL) => 2,
            ("restart", "on-failure") => 4,
            _ => return false,
        };
        if fields & bit != 0 {
            return false;
        }
        fields |= bit;
    }
    fields == 7
}

const DIRS: &[&str] = &[
    "/users/1000",
    "/users/1000/home",
    "/users/1000/config",
    "/users/1000/data",
    "/var/log",
    "/var/lib",
];

pub(crate) const CONFIG_PATH: &str = "/users/1000/config/session.conf";
pub(crate) const MARKER_PATH: &str = "/persist/.installed-minimal-v1";
const DEFAULT_CONFIG: &[u8] = b"profile=minimal-v1\n";
const MARKER: &[u8] = b"schema=1\n";
const MAX_STAGES: usize = 4;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Kind { File, Directory, Other }

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum NewEntry { Created, Exists }

/// All paths are known locally and refer to ordinary mounted Data. No
/// privileged operation, repair, deletion, or overwrite is part of provisioning.
pub(crate) trait Data {
    fn kind(&mut self, path: &str) -> Result<Option<Kind>, isize>;
    fn mkdir(&mut self, path: &str) -> Result<NewEntry, isize>;
    /// False for differing length/content, or a non-regular file. If exact,
    /// `sync` requests a successful fsync on the same description before use.
    fn matches(&mut self, path: &str, data: &[u8], sync: bool) -> Result<bool, isize>;
    fn create_synced(&mut self, path: &str, data: &[u8]) -> Result<NewEntry, isize>;
    /// Native DunitFS rename must fail on an existing destination.
    fn rename_new(&mut self, old: &str, new: &str) -> Result<NewEntry, isize>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Provisioned { Complete, AlreadyComplete, Repaired }

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum FailureKind { PathCollision, InvalidMarker, NoStagingName, Io(isize) }

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Failure {
    pub(crate) path: &'static str,
    pub(crate) kind: FailureKind,
}

fn error(path: &'static str, kind: FailureKind) -> Failure {
    Failure { path, kind }
}

fn io<T>(path: &'static str, value: Result<T, isize>) -> Result<T, Failure> {
    value.map_err(|errno| error(path, FailureKind::Io(errno)))
}

/// Accept pre-existing regular user config as-is, but never accept an invalid
/// completion marker. A previously completed schema is rechecked every boot.
fn check_file(fs: &mut impl Data, path: &'static str, exact: Option<&[u8]>) -> Result<bool, Failure> {
    match io(path, fs.kind(path))? {
        None => Ok(false),
        Some(Kind::File) => {
            if let Some(contents) = exact {
                if !io(path, fs.matches(path, contents, false))? {
                    return Err(error(path, FailureKind::InvalidMarker));
                }
            }
            Ok(true)
        }
        Some(_) => Err(error(path, FailureKind::PathCollision)),
    }
}

fn publish_file(
    fs: &mut impl Data, path: &'static str, data: &[u8], exact: Option<&[u8]>,
) -> Result<bool, Failure> {
    if check_file(fs, path, exact)? {
        return Ok(false);
    }
    // A reset may leave an already synced stage. Resume only if the whole
    // payload is exactly ours and syncing it again succeeds. Never remove,
    // truncate or adopt a different occupant of a reserved staging name.
    for attempt in 0..MAX_STAGES {
        let temporary = format!("{path}.dunit-pending.{attempt}");
        if io(path, fs.create_synced(&temporary, data))? == NewEntry::Exists
            && (io(path, fs.kind(&temporary))? != Some(Kind::File)
                || !io(path, fs.matches(&temporary, data, true))?)
        {
            continue;
        }
        return match io(path, fs.rename_new(&temporary, path))? {
            NewEntry::Created => Ok(true),
            NewEntry::Exists if check_file(fs, path, exact)? => Ok(false),
            NewEntry::Exists => Err(error(path, FailureKind::PathCollision)),
        };
    }
    Err(error(path, FailureKind::NoStagingName))
}

pub(crate) fn provision(fs: &mut impl Data) -> Result<Provisioned, Failure> {
    let had_marker = check_file(fs, MARKER_PATH, Some(MARKER))?;
    let mut changed = false;
    for &path in DIRS {
        if io(path, fs.kind(path))?.is_none() {
            changed |= io(path, fs.mkdir(path))? == NewEntry::Created;
        }
        if io(path, fs.kind(path))? != Some(Kind::Directory) {
            return Err(error(path, FailureKind::PathCollision));
        }
    }
    changed |= publish_file(fs, CONFIG_PATH, DEFAULT_CONFIG, None)?;
    // Publish marker only after all required directories and a regular config
    // exist. mkdir and no-replace rename publish their metadata synchronously.
    if had_marker {
        Ok(if changed { Provisioned::Repaired } else { Provisioned::AlreadyComplete })
    } else {
        publish_file(fs, MARKER_PATH, MARKER, Some(MARKER))?;
        Ok(Provisioned::Complete)
    }
}
