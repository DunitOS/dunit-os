// Keep one executable search policy with libdunit. The generator copies the
// exact pinned userspace source, not a Linux fallback or a second path parser.
#[path = "dunit_exec_path.rs"]
mod executable_path;

fn launch(
    program: &CString,
    pathlist: Option<&str>,
    actions: &Actions,
    argv: &[*mut c_char],
    envp: &[*mut c_char],
) -> io::Result<i32> {
    let attempt = |path: &CString| -> io::Result<i32> {
        let mut pid = -1;
        pstatus(unsafe {
            posix_spawn(
                &mut pid, path.as_ptr(), actions.0.as_ptr(), ptr::null(),
                argv.as_ptr(), envp.as_ptr(),
            )
        })?;
        if pid <= 0 {
            rtabort!("Dunit spawn returned invalid PID");
        }
        Ok(pid)
    };

    let name = program.to_str().map_err(|_| invalid())?;
    if name.contains('/') {
        // Explicit relative paths are resolved by the native SpawnArgs
        // transaction *after* child-only chdir, exactly like absolute paths.
        return attempt(program);
    }

    // One captured child environment is both the path search source and the
    // environment delivered to the child. Calling native spawnp would read
    // the parent's live env instead, violating env_clear and env("PATH", ...).
    let pathlist = pathlist.unwrap_or("");
    let mut denied = false;
    for candidate in executable_path::candidates(name, pathlist, "/") {
        if candidate.len() > crate::sys::path::DUNIT_MAX_PATH {
            return Err(io::Error::from_raw_os_error(36)); // ENAMETOOLONG
        }
        let path = CString::new(candidate).map_err(|_| invalid())?;
        match attempt(&path) {
            Ok(pid) => return Ok(pid),
            Err(error) => match error.raw_os_error() {
                Some(13) => denied = true, // EACCES; same as native posix_spawnp
                Some(2 | 20) => {}         // ENOENT or ENOTDIR; try next absolute directory
                // Do not conceal an invalid executable, invalid cwd, or any
                // other native failure by executing a different candidate.
                _ => return Err(error),
            },
        }
    }
    Err(io::Error::from_raw_os_error(if denied { 13 } else { 2 }))
}
