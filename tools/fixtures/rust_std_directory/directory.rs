// Native musl directory snapshots. The DIR* is a userspace allocation, not
// a descriptor capability; return owned entries and release it before publication.
#[repr(C)]
struct NativeDirent {
    ino: u64,
    offset: i64,
    record_len: u16,
    kind: u8,
    name: [u8; 256],
}

const _: () = {
    assert!(core::mem::size_of::<NativeDirent>() == 280);
    assert!(core::mem::align_of::<NativeDirent>() == 8);
    assert!(core::mem::offset_of!(NativeDirent, record_len) == 16);
    assert!(core::mem::offset_of!(NativeDirent, kind) == 18);
    assert!(core::mem::offset_of!(NativeDirent, name) == 19);
};

unsafe extern "C" {
    fn opendir(name: *const c_char) -> *mut core::ffi::c_void;
    fn readdir_r(
        dir: *mut core::ffi::c_void,
        out: *mut NativeDirent,
        result: *mut *mut NativeDirent,
    ) -> c_int;
    fn closedir(dir: *mut core::ffi::c_void) -> c_int;
}

struct NativeDirectory(core::ptr::NonNull<core::ffi::c_void>);

impl Drop for NativeDirectory {
    fn drop(&mut self) {
        // On this Dunit libc closedir releases the owning snapshot allocation.
        let _ = unsafe { closedir(self.0.as_ptr()) };
    }
}

fn directory_error() -> io::Error {
    io::Error::from_raw_os_error(5)
}

impl NativeDirectory {
    fn next_entry(&mut self) -> io::Result<Option<(OsString, FileType)>> {
        // readdir_r copies only the record's d_reclen bytes into this object.
        // Zero-initialize the full output, including the unused name tail.
        let mut record = MaybeUninit::<NativeDirent>::zeroed();
        let mut result = core::ptr::null_mut();
        let code = unsafe { readdir_r(self.0.as_ptr(), record.as_mut_ptr(), &mut result) };
        if code != 0 {
            return Err(if code > 0 { io::Error::from_raw_os_error(code) } else { directory_error() });
        }
        if result.is_null() {
            return Ok(None);
        }
        if result != record.as_mut_ptr() {
            return Err(directory_error());
        }
        let record = unsafe { record.assume_init() };
        let offset = core::mem::offset_of!(NativeDirent, name);
        let len = usize::from(record.record_len);
        if len <= offset || len > core::mem::size_of::<NativeDirent>() || len % 8 != 0 {
            return Err(directory_error());
        }
        let name = &record.name[..(len - offset).min(record.name.len())];
        let nul = name.iter().position(|&b| b == 0).ok_or_else(directory_error)?;
        let name = core::str::from_utf8(&name[..nul]).map_err(|_| directory_error())?;
        if name.is_empty() || name.len() > 64 || name.contains('/') {
            return Err(directory_error());
        }
        let kind = match record.kind {
            4 => FileType::Directory,
            8 => FileType::Regular,
            2 => FileType::Device,
            _ => return Err(directory_error()),
        };
        Ok(Some((OsString::from(name), kind)))
    }
}

struct DirectoryPaths {
    display: PathBuf,
    absolute: PathBuf,
}

pub struct ReadDir {
    paths: crate::sync::Arc<DirectoryPaths>,
    entries: crate::vec::IntoIter<DirEntry>,
}

pub struct DirEntry {
    paths: crate::sync::Arc<DirectoryPaths>,
    name: OsString,
    kind: FileType,
}

impl ReadDir {
    // The pinned musl stream has no real directory fd; do not pretend to
    // support the unstable descriptor-anchor API.
    pub fn dir(&self) -> io::Result<Dir> {
        unsupported()
    }
}

impl fmt::Debug for ReadDir {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("ReadDir").field(&self.paths.display).finish()
    }
}

impl Iterator for ReadDir {
    type Item = io::Result<DirEntry>;
    fn next(&mut self) -> Option<Self::Item> {
        self.entries.next().map(Ok)
    }
}

impl DirEntry {
    pub fn path(&self) -> PathBuf {
        self.paths.display.join(&self.name)
    }
    pub fn file_name(&self) -> OsString {
        self.name.clone()
    }
    pub fn metadata(&self) -> io::Result<FileAttr> {
        // This is a path lookup, not an inode-anchored operation. A renamed
        // or replaced entry is not guaranteed to stay the same object.
        lstat(&self.paths.absolute.join(&self.name))
    }
    pub fn file_type(&self) -> io::Result<FileType> {
        Ok(self.kind)
    }
}

pub fn readdir(p: &Path) -> io::Result<ReadDir> {
    // Resolve the original cwd once. Later cwd changes must not retarget
    // metadata lookups for names returned by this snapshot.
    let absolute = crate::path::absolute(p)?;
    let dir = path(&absolute, &|p| {
        let ptr = unsafe { opendir(p.as_ptr()) };
        core::ptr::NonNull::new(ptr).map(NativeDirectory).ok_or_else(err)
    })?;
    let paths = crate::sync::Arc::new(DirectoryPaths {
        display: p.to_path_buf(),
        absolute,
    });
    let mut dir = dir;
    let mut entries = Vec::new();
    while let Some((name, kind)) = dir.next_entry()? {
        if name == "." || name == ".." {
            continue;
        }
        // Native cap: fewer than 1024 entries is the complete stream bound.
        if entries.len() == 1023 {
            return Err(io::Error::from_raw_os_error(75));
        }
        entries.push(DirEntry { paths: paths.clone(), name, kind });
    }
    Ok(ReadDir { paths, entries: entries.into_iter() })
}
