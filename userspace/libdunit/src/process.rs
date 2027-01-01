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
    #[cfg(feature = "private-wing-dwm-cohort-fixture")]
    Dwm([u32; crate::private_wing_dwm_fixture::UI_SOURCES.len()+1]),
    #[cfg(feature = "private-wing-dwm-cohort-fixture")]
    DwmUi,
    Web { core_id: u64, peer_core_id: u64, fds: [u32; 2] },
    #[cfg(feature = "private-wing-audio-fixture")]
    WebWithAudio { core_id: u64, peer_core_id: u64, fds: [u32; 3] },
    #[cfg(all(feature="private-wing-audio-fixture",not(feature="private-wing-scoped-pair-audio")))]
    AudioService { fd: u32 },
    #[cfg(feature="private-wing-scoped-pair-audio")]
    AudioServicePair { fds: [u32;2] },
    Network { core_id: u64, peer_core_id: u64, fds: [u32; 2] },
    #[cfg(feature="private-wing-dwm-web-replacement")]
    NetworkWithReserve { core_id: u64, peer_core_id: u64, fds: [u32; 3] },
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
        #[cfg(feature = "private-wing-dwm-cohort-fixture")]
        WingCohortLaunch::Dwm(fds) => {
            use crate::private_wing_dwm_fixture as wire;
            if path != wire::DWM || !valid_fds(&fds) || fds.iter().any(|fd| wire::UI_SOURCES.contains(fd) || *fd == wire::REPORT_FD) { return crate::EINVAL; }
            if !private_dwm_boot_authority() { return crate::EACCES; }
            if !fds.iter().copied().all(private_packet_ready) { return crate::EBADF; }
            if !no_ambient_spawn_fds() { return crate::EBUSY; }
            let actions = [SpawnAction::Dup { src: fds[0], dst: 30 },
                SpawnAction::Dup { src: fds[1], dst: 31 },
                SpawnAction::Dup { src: fds[2], dst: 32 },
                SpawnAction::Dup { src: fds[3], dst: wire::REPORT_FD },
                #[cfg(feature="private-wing-dwm-web-replacement")]
                SpawnAction::Dup { src: fds[4], dst: wire::UI_SOURCES[3] }];
            spawn_actions_block(path, &[path, wire::DWM_ARG], core::iter::empty::<&str>(), &actions)
        }
        #[cfg(feature = "private-wing-dwm-cohort-fixture")]
        WingCohortLaunch::DwmUi => {
            use crate::private_wing_dwm_fixture as wire;
            if path != wire::UI { return crate::EINVAL; }
            if crate::process_launch_state_v1() != crate::PROCESS_LAUNCH_ORDINARY as isize { return crate::EACCES; }
            if !wire::UI_SOURCES.iter().copied().all(private_packet_ready) || !private_packet_ready(wire::REPORT_FD) { return crate::EBADF; }
            if !no_ambient_spawn_fds() { return crate::EBUSY; }
            let Ok(dwm_pid) = u32::try_from(crate::syscall0(crate::SYSCALL_GET_PID)) else {
                return crate::EIO;
            };
            if dwm_pid <= 1 || dwm_pid == u32::MAX { return crate::EACCES; }
            let expected = format!("{dwm_pid}");
            let actions = [SpawnAction::Dup { src: wire::UI_SOURCES[0], dst: 20 },
                SpawnAction::Dup { src: wire::UI_SOURCES[1], dst: 21 },
                SpawnAction::Dup { src: wire::UI_SOURCES[2], dst: 22 },
                #[cfg(feature="private-wing-dwm-web-replacement")]
                SpawnAction::Dup { src: wire::UI_SOURCES[3], dst: 23 }];
            // The report remains CLOEXEC; no DWM authority or other endpoint
            // is copied. The selected GUI checks the actual Bootstrap sender
            // against this spawning process, not arbitrary supplied metadata.
            spawn_actions_block(path, &[path, wire::UI_ARG, &expected], blank.into_iter(), &actions)
        }
        WingCohortLaunch::Ui(fds) if valid_fds(&fds) => {
            let actions = [SpawnAction::Dup { src: fds[0], dst: 20 },
                SpawnAction::Dup { src: fds[1], dst: 21 },
                SpawnAction::Dup { src: fds[2], dst: 22 }];
            spawn_actions_block(path, &[path, "--dunit-private-cohort"], blank.into_iter(), &actions)
        }
        #[cfg(feature="private-wing-scoped-pair-audio")]
        WingCohortLaunch::AudioServicePair { fds } => {
            use crate::private_wing_audio_fixture as audio;
            if path!=audio::SERVICE || !audio::valid_pair_source_fds(&fds){return crate::EINVAL;}
            if !private_dwm_boot_authority(){return crate::EACCES;}
            if !fds.iter().copied().all(private_packet_ready){return crate::EBADF;}
            if !no_ambient_spawn_fds(){return crate::EBUSY;}
            let actions=[SpawnAction::Dup{src:fds[0],dst:audio::AUDIO_FD},
                         SpawnAction::Dup{src:fds[1],dst:audio::PAIR_FD}];
            spawn_actions_block(path,&[path,audio::PAIR_ARG],core::iter::empty::<&str>(),&actions)
        }
        #[cfg(all(feature="private-wing-audio-fixture",not(feature="private-wing-scoped-pair-audio")))]
        WingCohortLaunch::AudioService { fd } => {
            use crate::private_wing_audio_fixture as audio;
            if path != audio::SERVICE || !valid_fds(&[fd]) || fd == audio::AUDIO_FD { return crate::EINVAL; }
            if !private_dwm_boot_authority() { return crate::EACCES; }
            if !private_packet_ready(fd) { return crate::EBADF; }
            if !no_ambient_spawn_fds() { return crate::EBUSY; }
            let actions = [SpawnAction::Dup { src: fd, dst: audio::AUDIO_FD }];
            // Exactly one typed service-side peer; no inherited service roots.
            spawn_actions_block(path, &[path, audio::ARG], core::iter::empty::<&str>(), &actions)
        }
        #[cfg(feature = "private-wing-audio-fixture")]
        WingCohortLaunch::WebWithAudio { core_id, peer_core_id, fds } => {
            use crate::{private_wing_audio_fixture as audio, private_wing_dwm_fixture as dwm};
            if path != dwm::WEB || !valid_ids(core_id, peer_core_id) || !valid_fds(&fds)
                || fds.contains(&audio::AUDIO_FD) { return crate::EINVAL; }
            if !private_dwm_boot_authority() { return crate::EACCES; }
            if !fds.iter().copied().all(private_packet_ready) { return crate::EBADF; }
            if !no_ambient_spawn_fds() { return crate::EBUSY; }
            let id = format!("{core_id}");
            let peer = format!("{peer_core_id}");
            let actions = [SpawnAction::Dup { src: fds[0], dst: 20 },
                SpawnAction::Dup { src: fds[1], dst: 21 },
                SpawnAction::Dup { src: fds[2], dst: audio::AUDIO_FD }];
            spawn_actions_block(path, &[path, &id, "20", &peer, audio::ARG], blank.into_iter(), &actions)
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
            spawn_wing_network(path, core_id, peer_core_id, fds, None)
        }
        #[cfg(feature="private-wing-dwm-web-replacement")]
        WingCohortLaunch::NetworkWithReserve { core_id, peer_core_id, fds }
            if path == crate::private_wing_dwm_fixture::NETWORK && valid_ids(core_id, peer_core_id)
                && valid_fds(&fds) && private_dwm_boot_authority() && no_ambient_spawn_fds()
                && fds.iter().copied().all(private_packet_ready) => {
            spawn_wing_network(path, core_id, peer_core_id, [fds[0],fds[1]], Some(fds[2]))
        }
        _ => crate::EINVAL,
    }
}

// Private fixed role only; never accepts a path or descriptor action from WNGC.
#[cfg(feature="private-wing-cohort-fixture")]
fn spawn_wing_network(path:&str, core_id:u64, peer_core_id:u64, fds:[u32;2], reserve:Option<u32>)->isize {
    use alloc::format;
    let Ok(pid)=u32::try_from(crate::syscall0(crate::SYSCALL_GET_PID)) else {return crate::EIO;};
    if pid==0{return crate::EIO;}
    let id=format!("{core_id}"); let peer=format!("{peer_core_id}");
    let sender=format!("DUNIT_NET_SUPERVISOR={pid}");
    let exact=["DUNIT_NET_ROOT=",&sender,"DUNIT_NET_COUNT=1",
        "GIO_MODULE_DIR=/system/boot-services/wing-trust/no-dynamic-modules"];
    let actions=[SpawnAction::Dup{src:fds[0],dst:20}, SpawnAction::Dup{src:fds[1],dst:21},
        SpawnAction::Dup{src:reserve.unwrap_or(0),dst:22}];
    let n=if reserve.is_some(){3}else{2};
    spawn_actions_block(path,&[path,&id,"20",&peer],exact.into_iter(),&actions[..n])
}

#[cfg(feature = "private-wing-dwm-cohort-fixture")]
fn private_dwm_boot_authority() -> bool {
    // Logical boot supervisor "PID 1" is not numeric kernel task ID 1.
    // Observe the actual existing boot-injected handle and reject ordinary
    // launch. Rights query alone is not a type/identity attestation; only
    // the kernel's later NetRoot/direct-child grant transaction can grant.
    let Ok(pid) = u32::try_from(crate::syscall0(crate::SYSCALL_GET_PID)) else { return false; };
    if pid == 0 || pid == u32::MAX || crate::process_launch_state_v1() != crate::PROCESS_LAUNCH_DENIED as isize {
        return false;
    }
    let Some(root) = crate::getenv("DUNIT_NET_ROOT").and_then(|v| v.parse::<u32>().ok()).filter(|&v| v != 0) else { return false; };
    crate::handle_rights(root) == crate::RIGHT_NET_CONTROL as isize
}

#[cfg(feature = "private-wing-dwm-cohort-fixture")]
fn private_packet_ready(fd: u32) -> bool {
    let mut info = [0u8; 32];
    if crate::syscall6(crate::SYSCALL_LOCAL_PACKET_OP, 0, fd as usize,
        info.as_mut_ptr() as usize, info.len(), 0, 0) != 0 { return false; }
    let fields = |i: usize| u32::from_le_bytes(info[i * 4..i * 4 + 4].try_into().unwrap());
    let state = fields(5);
    fields(0) == 1 && fields(1) == 32 && fields(2) == 1
        && fields(6) == 0 && fields(7) == 0 && state & !31 == 0
        && state & (1 | 8 | 16) == (1 | 8 | 16)
}

#[cfg(feature = "private-wing-dwm-cohort-fixture")]
fn no_ambient_spawn_fds() -> bool {
    // Native FCNTL command 0 gets the CLOEXEC bit. This is intentionally a
    // stricter private-profile gate, not a change to ordinary spawn policy.
    (3..1024).all(|fd| matches!(crate::syscall3(crate::SYSCALL_FCNTL, fd, 0, 0), crate::EBADF | 1))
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
