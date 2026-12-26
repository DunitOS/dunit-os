//! Syscall-boundary fault injection for first-file publication and session persistence.
use super::*;
use alloc::{collections::{BTreeMap, BTreeSet}, string::{String, ToString}, vec::Vec};

#[derive(Default)]
struct Mock {
    files: BTreeMap<String, Vec<u8>>,
    dirs: BTreeSet<String>,
    handles: BTreeMap<usize, String>,
    next: usize,
    user_read_error: Option<isize>,
    system_open_error: Option<isize>,
    write_error: Option<isize>,
    sync_error: Option<isize>,
    rename_error: Option<isize>,
    concurrent: bool,
    synced: bool,
    last_write: Option<String>,
}
impl Mock {
    fn with_system() -> Self {
        let mut io = Self::default();
        io.files.insert(CONFIG_PATH.into(), b"system settings".to_vec());
        io
    }
    fn stage(index: usize) -> String { format!("{USER_CONFIG_PATH}.pending.123.{index}") }
}
impl Store for Mock {
    fn read_user(&mut self) -> Result<(), isize> {
        if let Some(error) = self.user_read_error { return Err(error); }
        if self.files.contains_key(USER_CONFIG_PATH) { Ok(()) } else { Err(ENOENT) }
    }
    fn kind(&mut self, path: &str) -> Result<Option<u32>, isize> {
        Ok(if self.files.contains_key(path) { Some(FILE_TYPE_FILE) }
        else if self.dirs.contains(path) { Some(FILE_TYPE_DIRECTORY) } else { None })
    }
    fn mkdir(&mut self, path: &str) -> Result<(), isize> {
        if self.kind(path)?.is_some() { return Err(EEXIST); }
        self.dirs.insert(path.into()); Ok(())
    }
    fn open(&mut self, path: &str, flags: usize) -> Result<usize, isize> {
        if path == CONFIG_PATH {
            assert_eq!(flags, OPEN_WRITE);
            if let Some(error) = self.system_open_error { return Err(error); }
            if !self.files.contains_key(path) { return Err(ENOENT); }
        } else if path == USER_SESSION_PATH {
            assert_eq!(flags, OPEN_WRITE | OPEN_TRUNC);
            let bytes = self.files.get_mut(path).ok_or(ENOENT)?;
            bytes.clear();
            self.synced = false;
        } else {
            assert_eq!(flags, OPEN_CREATE | OPEN_WRITE | OPEN_EXCL);
            assert!(self.dirs.contains(CONFIG_DIR));
            if self.files.contains_key(path) || self.dirs.contains(path) { return Err(EEXIST); }
            self.files.insert(path.into(), Vec::new());
            self.synced = false;
        }
        self.next += 1;
        self.handles.insert(self.next, path.into());
        Ok(self.next)
    }
    fn write_existing(&mut self, path: &str, text: &str) -> Result<(), isize> {
        assert!(self.handles.is_empty());
        self.last_write = Some(path.to_string());
        *self.files.get_mut(path).expect("must be existing") = text.as_bytes().to_vec();
        Ok(())
    }
    fn write(&mut self, fd: usize, bytes: &[u8]) -> Result<usize, isize> {
        let path = &self.handles[&fd];
        let data = self.files.get_mut(path).unwrap();
        if !data.is_empty() {
            if let Some(error) = self.write_error { return Err(error); }
        }
        let count = bytes.len().min(7); // actual short transfer requires loop.
        data.extend_from_slice(&bytes[..count]);
        Ok(count)
    }
    fn sync(&mut self, fd: usize) -> Result<(), isize> {
        assert!(self.handles.contains_key(&fd));
        if let Some(error) = self.sync_error { return Err(error); }
        self.synced = true; Ok(())
    }
    fn close(&mut self, fd: usize) -> Result<(), isize> { self.handles.remove(&fd).unwrap(); Ok(()) }
    fn rename_new(&mut self, from: &str, to: &str) -> Result<(), isize> {
        assert!(self.synced && self.handles.is_empty());
        assert!(to == USER_CONFIG_PATH || to == USER_SESSION_PATH);
        if self.concurrent { self.files.insert(to.into(), b"concurrent profile".to_vec()); }
        if self.files.contains_key(to) { return Err(EEXIST); }
        if let Some(error) = self.rename_error { return Err(error); }
        let bytes = self.files.remove(from).unwrap();
        self.files.insert(to.into(), bytes); Ok(())
    }
    fn remove(&mut self, path: &str) {
        assert!(!self.handles.values().any(|p| p == path));
        assert!(path.starts_with(&format!("{USER_CONFIG_PATH}.pending."))
            || path.starts_with(&format!("{USER_SESSION_PATH}.pending.")));
        self.files.remove(path);
    }
    fn pid(&self) -> u32 { 123 }
}

#[test]
fn writable_live_system_is_unchanged_but_denied_system_gets_user_profile() {
    let mut live = Mock::with_system();
    assert_eq!(save_active_with(&mut live, "live edit"), Ok(()));
    assert_eq!(live.files[CONFIG_PATH], b"live edit");
    assert_eq!(live.last_write.as_deref(), Some(CONFIG_PATH));
    assert!(!live.files.contains_key(USER_CONFIG_PATH));
    assert!(live.dirs.is_empty());
    let mut installed = Mock::with_system();
    installed.system_open_error = Some(EACCES);
    assert_eq!(save_active_with(&mut installed, "complete edited user profile"), Ok(()));
    assert_eq!(installed.files[CONFIG_PATH], b"system settings");
    assert_eq!(installed.files[USER_CONFIG_PATH], b"complete edited user profile");
    assert!(installed.handles.is_empty());
    assert_eq!(installed.files.len(), 2);
    // Subsequent active saves go to the user even if System is writable again.
    installed.system_open_error = None;
    assert_eq!(save_active_with(&mut installed, "next edit"), Ok(()));
    assert_eq!(installed.files[CONFIG_PATH], b"system settings");
    assert_eq!(installed.files[USER_CONFIG_PATH], b"next edit");
}

#[test]
fn absent_system_first_publication_retires_only_its_own_stage_on_failure() {
    let mut io = Mock::default();
    let collision = Mock::stage(0);
    io.files.insert(collision.clone(), b"not ours".to_vec());
    let document = "complete profile with short writes";
    for (write, sync, rename) in [(Some(ENOSPC), None, None), (None, Some(EIO), None), (None, None, Some(EIO))] {
        io.write_error = write; io.sync_error = sync; io.rename_error = rename;
        assert!(save_active_with(&mut io, document).is_err());
        assert!(!io.files.contains_key(USER_CONFIG_PATH));
        assert_eq!(io.files.len(), 1);
        assert_eq!(io.files[&collision], b"not ours");
        assert!(io.handles.is_empty());
    }
    io.write_error = None; io.sync_error = None; io.rename_error = None;
    io.concurrent = true;
    assert_eq!(save_active_with(&mut io, document), Err(EEXIST));
    assert_eq!(io.files[USER_CONFIG_PATH], b"concurrent profile");
    assert_eq!(io.files[&collision], b"not ours");
    assert_eq!(io.files.len(), 2);
    io.files.remove(USER_CONFIG_PATH); io.concurrent = false;
    assert_eq!(save_active_with(&mut io, document), Ok(()));
    assert_eq!(io.files[USER_CONFIG_PATH], document.as_bytes());
    assert_eq!(io.files[&collision], b"not ours");
}

#[test]
fn transient_system_error_or_corrupt_user_does_not_switch_profile() {
    let mut io = Mock::with_system();
    io.system_open_error = Some(EIO);
    assert_eq!(save_active_with(&mut io, "wrong fallback"), Err(EIO));
    assert_eq!(io.files.len(), 1);
    io.system_open_error = None;
    io.user_read_error = Some(libdunit::EINVAL);
    io.files.insert(USER_CONFIG_PATH.into(), b"invalid user".to_vec());
    assert_eq!(save_active_with(&mut io, "wrong fallback"), Err(libdunit::EINVAL));
    assert_eq!(io.files[USER_CONFIG_PATH], b"invalid user");
    assert_eq!(io.files[CONFIG_PATH], b"system settings");
    // Only the explicit import can intentionally repair an invalid user file.
    assert_eq!(save_user_with(&mut io, "repaired user"), Ok(()));
    assert_eq!(io.files[USER_CONFIG_PATH], b"repaired user");
    let mut bad = Mock::default();
    bad.files.insert(CONFIG_DIR.into(), b"collision".to_vec());
    assert_eq!(save_active_with(&mut bad, "not published"), Err(ENOTDIR));
    assert_eq!(bad.files[CONFIG_DIR], b"collision");
}

#[test]
fn session_never_bypasses_available_data_or_changes_desktop_profile() {
    let mut io = Mock::with_system();
    io.files.insert(SESSION_PATH.into(), b"legacy geometry".to_vec());
    assert_eq!(save_session_with(&mut io, "legacy edit"), Ok(()));
    assert_eq!(io.files[SESSION_PATH], b"legacy edit");
    assert_eq!(io.last_write.as_deref(), Some(SESSION_PATH));
    io.dirs.insert(PERSIST_DIR.into());
    io.files.insert(USER_CONFIG_PATH.into(), b"personal settings".to_vec());
    assert_eq!(save_session_with(&mut io, "first persisted geometry"), Ok(()));
    assert_eq!(io.files[SESSION_PATH], b"legacy edit");
    assert_eq!(io.files[USER_SESSION_PATH], b"first persisted geometry");
    assert!(io.dirs.contains(CONFIG_DIR));
    assert!(io.synced && io.handles.is_empty());
    assert_eq!(save_session_with(&mut io, "updated geometry"), Ok(()));
    assert_eq!(io.files[USER_SESSION_PATH], b"updated geometry");
    assert_eq!(io.files[USER_CONFIG_PATH], b"personal settings");
    assert_eq!(io.files[CONFIG_PATH], b"system settings");
    assert!(io.synced && io.handles.is_empty());
}

#[test]
fn session_failed_first_save_retains_legacy_and_foreign_stage() {
    let mut io = Mock::with_system();
    io.dirs.insert(PERSIST_DIR.into());
    io.dirs.insert(CONFIG_DIR.into());
    io.files.insert(SESSION_PATH.into(), b"old state".to_vec());
    let collision = format!("{USER_SESSION_PATH}.pending.123.0");
    io.files.insert(collision.clone(), b"foreign stage".to_vec());
    for (write, sync, rename) in [(Some(ENOSPC), None, None), (None, Some(EIO), None), (None, None, Some(EIO))] {
        io.write_error = write; io.sync_error = sync; io.rename_error = rename;
        assert!(save_session_with(&mut io, "new geometry with short writes").is_err());
        assert!(!io.files.contains_key(USER_SESSION_PATH));
        assert_eq!(io.files[SESSION_PATH], b"old state");
        assert_eq!(io.files[&collision], b"foreign stage");
        assert_eq!(io.files.len(), 3);
        assert!(io.handles.is_empty());
    }
    io.write_error = None; io.sync_error = None; io.rename_error = None;
    io.concurrent = true;
    assert_eq!(save_session_with(&mut io, "new geometry"), Err(EEXIST));
    assert_eq!(io.files[USER_SESSION_PATH], b"concurrent profile");
    assert_eq!(io.files[&collision], b"foreign stage");
    io.concurrent = false;
    io.sync_error = Some(EIO);
    assert_eq!(save_session_with(&mut io, "new geometry"), Err(EIO));
    assert!(!io.synced && io.handles.is_empty());
}

#[test]
fn invalid_data_path_does_not_fall_back_to_legacy() {
    let mut io = Mock::with_system();
    io.files.insert(SESSION_PATH.into(), b"legacy".to_vec());
    io.files.insert(PERSIST_DIR.into(), b"not directory".to_vec());
    assert_eq!(save_session_with(&mut io,"not saved"), Err(ENOTDIR));
    io.files.remove(PERSIST_DIR); io.dirs.insert(PERSIST_DIR.into());
    io.files.insert(CONFIG_DIR.into(), b"not directory".to_vec());
    assert_eq!(save_session_with(&mut io,"not saved"), Err(ENOTDIR));
    io.files.remove(CONFIG_DIR); io.dirs.insert(CONFIG_DIR.into());
    io.dirs.insert(USER_SESSION_PATH.into());
    assert_eq!(save_session_with(&mut io,"not saved"), Err(EACCES));
    assert_eq!(io.files[SESSION_PATH], b"legacy");
    assert!(io.handles.is_empty());
}
