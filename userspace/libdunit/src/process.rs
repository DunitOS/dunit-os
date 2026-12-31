//! Executable name lookup belongs to userspace; kernel spawn takes a path.
use alloc::string::String;
use alloc::vec::Vec;

/// ABI v0 opt-in: unflagged legacy PTY blocks ignore the formerly unused r9.
pub const PTY_ARGV_BLOCK_FLAG: usize = 1usize << 63;

/// Explicit additions replace inherited keys instead of producing duplicate
/// entries whose meaning would depend on a libc's first/last-match behavior.
pub(crate) fn environment(extra: &[&str]) -> Vec<String> {
    let mut result = Vec::new();
    for index in 0..1024 {
        let Some(entry) = (unsafe { crate::env_get(crate::RUNTIME_ENVP, index) }) else {
            break;
        };
        let key = entry.split('=').next().unwrap_or("");
        if extra
            .iter()
            .any(|value| value.split('=').next() == Some(key))
        {
            continue;
        }
        result.push(String::from(entry));
    }
    for entry in extra {
        result.push(String::from(*entry));
    }
    result
}

pub fn resolve_program(name: &str) -> Result<String, isize> {
    let path = if name.contains('/') {
        String::new()
    } else if let Some(value) = crate::getenv("PATH") {
        String::from(value)
    } else {
        crate::read_to_string("/assets/exec-path")?
    };
    let mut buffer = [0u8; 256];
    let size = crate::getcwd(&mut buffer);
    if size < 0 {
        return Err(size);
    }
    let cwd = core::str::from_utf8(&buffer[..size as usize]).map_err(|_| crate::EINVAL)?;
    let mut error = crate::ENOENT;
    for candidate in crate::exec_path::candidates(name, &path, cwd) {
        let mut stat = crate::FileStat::default();
        let result = crate::stat(&candidate, &mut stat);
        if result == 0 && stat.file_type == crate::FILE_TYPE_FILE {
            return Ok(candidate);
        }
        if result < 0 && result != crate::ENOENT {
            error = result;
        }
    }
    Err(error)
}

pub enum SpawnAction {
    Close(u32),
    Dup { src: u32, dst: u32 },
}

const SPAWN_EXTENDED: usize = 1usize << 63;

pub fn spawn_args_env_actions(
    path: &str,
    argv: &[&str],
    extra: &[&str],
    actions: &[SpawnAction],
) -> isize {
    if argv.is_empty()
        || argv.iter().chain(extra.iter()).any(|s| s.as_bytes().contains(&0))
        || extra
            .iter()
            .any(|value| !value.split_once('=').is_some_and(|(key, _)| !key.is_empty()))
    {
        return crate::EINVAL;
    }
    let resolved = match resolve_program(path) {
        Ok(path) => path,
        Err(error) => return error,
    };
    let env = environment(extra);
    spawn_actions_block(&resolved, argv, env.iter().map(String::as_str), actions)
}

/// Existing spawn transaction with an explicit replacement environment, for the
/// sealed private Viewer fixture only. Inherited grant strings are not copied.
#[cfg(feature = "private-viewer-fixture")]
#[doc(hidden)]
pub fn spawn_with_fixture_env(
    path: &str,
    argv: &[&str],
    env: &[&str],
    actions: &[SpawnAction],
) -> isize {
    use crate::private_viewer_fixture::{COMPOSITOR, VIEWER};
    let allowed_launch = match (path, argv, env) {
        (COMPOSITOR, [COMPOSITOR, "--private-viewer", a, b, c], []) => [a, b, c]
            .iter().all(|fd| fd.parse::<u32>().is_ok_and(|fd| fd >= 3)),
        (VIEWER, [VIEWER, "--private-viewer", a, b], ["DUNIT_APP_ID=gui_browser"]) => [a, b]
            .iter().all(|fd| fd.parse::<u32>().is_ok_and(|fd| fd >= 3)),
        _ => false,
    };
    if !allowed_launch {
        return crate::EINVAL;
    }
    spawn_actions_block(path, argv, env.iter().copied(), actions)
}

/// Exact private Wing cohort role shape. This developer-only helper carries no
/// grant or inherent authority; the sealed PID1 caller owns validated static
/// role paths, private endpoints and the actual child/grant lifetime.
#[cfg(feature = "private-wing-cohort-fixture")]
#[doc(hidden)]
pub enum WingCohortLaunch {
    Ui([u32; 3]),
    Web { core_id: u64, peer_core_id: u64, fds: [u32; 2] },
    Network { core_id: u64, peer_core_id: u64, fds: [u32; 2] },
}

/// Existing extended SpawnArgs wire with an exact replacement environment, no
/// arbitrary env or file action parameters. Do not copy RUNTIME_ENVP. The
/// ordinary spawn_args_env_actions contract deliberately retains inheritance.
#[cfg(feature = "private-wing-cohort-fixture")]
#[doc(hidden)]
pub fn spawn_with_wing_role(path: &str, role: WingCohortLaunch) -> isize {
    use alloc::format;
    let valid_path = path.strip_prefix("/system/libexec/").is_some_and(|b|
        !b.is_empty() && b.len() <= 96 && b != "." && b != ".."
            && b.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_')));
    let valid_fds = |fds: &[u32]| {
        fds.iter().enumerate().all(|(i, &fd)| fd >= 3 && fd < 1024
            && !matches!(fd, 20 | 21 | 22) && !fds[..i].contains(&fd))
    };
    if !valid_path { return crate::EINVAL; }
    let valid_ids = |core_id: u64, peer_core_id: u64| core_id > 0 && core_id < u64::MAX - 1
        && peer_core_id > 0 && peer_core_id < u64::MAX - 1 && core_id != peer_core_id;
    let blank = ["DUNIT_NET_ROOT=", "DUNIT_NET_SUPERVISOR=", "DUNIT_NET_COUNT="];
    match role {
        WingCohortLaunch::Ui(fds) if valid_fds(&fds) => {
            let actions = [SpawnAction::Dup { src: fds[0], dst: 20 },
                SpawnAction::Dup { src: fds[1], dst: 21 },
                SpawnAction::Dup { src: fds[2], dst: 22 }];
            spawn_actions_block(path, &[path, "--dunit-private-cohort"], blank.into_iter(), &actions)
        }
        WingCohortLaunch::Web { core_id, peer_core_id, fds }
            if valid_ids(core_id, peer_core_id) && valid_fds(&fds) => {
            let id = format!("{core_id}");
            let peer = format!("{peer_core_id}");
            let actions = [SpawnAction::Dup { src: fds[0], dst: 20 },
                SpawnAction::Dup { src: fds[1], dst: 21 }];
            spawn_actions_block(path, &[path, &id, "20", &peer], blank.into_iter(), &actions)
        }
        WingCohortLaunch::Network { core_id, peer_core_id, fds }
            if valid_ids(core_id, peer_core_id) && valid_fds(&fds) => {
            let Ok(pid) = u32::try_from(crate::syscall0(crate::SYSCALL_GET_PID)) else {
                return crate::EIO;
            };
            if pid == 0 { return crate::EIO; }
            let id = format!("{core_id}");
            let peer = format!("{peer_core_id}");
            let sender = format!("DUNIT_NET_SUPERVISOR={pid}");
            let actions = [SpawnAction::Dup { src: fds[0], dst: 20 },
                SpawnAction::Dup { src: fds[1], dst: 21 }];
            // This sealed, deliberately absent path prevents scanning the
            // mutable default /system/lib/gio module cache. No dynamic module
            // path or TLS configuration is supplied by a caller.
            let exact = ["DUNIT_NET_ROOT=", &sender, "DUNIT_NET_COUNT=1",
                "GIO_MODULE_DIR=/system/boot-services/wing-trust/no-dynamic-modules"];
            spawn_actions_block(path, &[path, &id, "20", &peer], exact.into_iter(), &actions)
        }
        _ => crate::EINVAL,
    }
}

fn spawn_actions_block<'a>(
    resolved: &str,
    argv: &[&'a str],
    env: impl Iterator<Item = &'a str>,
    actions: &[SpawnAction],
) -> isize {
    let mut block = Vec::new();
    for value in argv.iter().copied().chain(env) {
        block.extend_from_slice(value.as_bytes());
        block.push(0);
    }
    let strings_end = block.len();
    for action in actions {
        let (tag, fd, src) = match *action {
            SpawnAction::Close(fd) => (1u32, fd, 0u32),
            SpawnAction::Dup { src, dst } => (2u32, dst, src),
        };
        block.extend_from_slice(&tag.to_le_bytes());
        block.extend_from_slice(&fd.to_le_bytes());
        block.extend_from_slice(&src.to_le_bytes());
        block.extend_from_slice(&0u32.to_le_bytes());
        block.extend_from_slice(&0u32.to_le_bytes());
        block.extend_from_slice(&0u32.to_le_bytes());
    }
    crate::syscall6(
        crate::SYSCALL_SPAWN_ARGS,
        resolved.as_ptr() as usize,
        resolved.len(),
        block.as_ptr() as usize,
        block.len() | SPAWN_EXTENDED,
        argv.len(),
        strings_end,
    )
}

/// Spawn with explicit argv and inherited environment using the existing
/// SpawnArgs transaction (no file actions). Strings remain distinct; no shell
/// parsing occurs. Kernel limits and errors are preserved. This syscall creates
/// an unprivileged child, including when called by a privileged desktop service.
pub fn spawn_args(path:&str,argv:&[&str])->isize{spawn_args_env(path,argv,&[])}
/// Explicit environment additions replace inherited values. Arguments remain
/// literal UTF-8 strings and use the same unprivileged SpawnArgs mechanism.
pub fn spawn_args_env(path: &str, argv: &[&str], extra:&[&str]) -> isize {
    if argv.is_empty() || argv.iter().chain(extra.iter()).any(|s| s.as_bytes().contains(&0))
        ||extra.iter().any(|value|!value.split_once('=').is_some_and(|(key,_)|!key.is_empty())) {
        return crate::EINVAL;
    }
    let resolved = match resolve_program(path) {
        Ok(path) => path,
        Err(error) => return error,
    };
    let env = environment(extra);
    let mut block = Vec::new();
    for value in argv.iter().copied().chain(env.iter().map(String::as_str)) {
        block.extend_from_slice(value.as_bytes());
        block.push(0);
    }
    crate::syscall5(
        crate::SYSCALL_SPAWN_ARGS,
        resolved.as_ptr() as usize,
        resolved.len(),
        block.as_ptr() as usize,
        block.len(),
        argv.len(),
    )
}

/// A nonzero sixth argument selects argv followed by environment strings.
/// All strings are NUL terminated; empty arguments are preserved.
pub fn pty_spawn_args(path: &str, id: u32, argv: &[&str], env: &[&str]) -> isize {
    if argv.is_empty()
        || argv
            .iter()
            .chain(env.iter())
            .any(|s| s.as_bytes().contains(&0))
    {
        return crate::EINVAL;
    }
    let environment = environment(env);
    let env: Vec<&str> = environment.iter().map(|s| s.as_str()).collect();
    if argv.len() > 1024
        || argv
            .iter()
            .chain(env.iter())
            .try_fold(0usize, |size, s| size.checked_add(s.len())?.checked_add(1))
            .map(|size| size > 64 * 1024)
            .unwrap_or(true)
    {
        return crate::EINVAL;
    }
    let resolved = match resolve_program(path) {
        Ok(path) => path,
        Err(error) => return error,
    };
    let mut block = Vec::new();
    for string in argv.iter().chain(env.iter()) {
        block.extend_from_slice(string.as_bytes());
        block.push(0);
    }
    crate::syscall6(
        crate::SYSCALL_PTY_SPAWN,
        resolved.as_ptr() as usize,
        resolved.len(),
        id as usize,
        block.as_ptr() as usize,
        block.len() | PTY_ARGV_BLOCK_FLAG,
        argv.len(),
    )
}
