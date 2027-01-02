unsafe extern "C" {
    #[link_name = "realpath"]
    fn c_realpath(filename: *const c_char, resolved: *mut c_char) -> *mut c_char;
}

pub fn canonicalize(p: &Path) -> io::Result<PathBuf> {
    path(p, &|p| {
        // The pinned musl public API uses PATH_MAX == 4096 caller bytes.
        // Its native result is further bounded by the Dunit wire path cap.
        let mut out = [0xffu8; 4096];
        let ptr = out.as_mut_ptr().cast();
        let returned = unsafe { c_realpath(p.as_ptr(), ptr) };
        if returned.is_null() {
            return Err(err());
        }
        let eio = || io::Error::from_raw_os_error(5);
        if returned != ptr { return Err(eio()); }
        let end = out[..=crate::sys::path::DUNIT_MAX_PATH]
            .iter().position(|&b| b == 0).ok_or_else(eio)?;
        let name = core::str::from_utf8(&out[..end]).map_err(|_| eio())?;
        if !name.starts_with('/') { return Err(eio()); }
        Ok(PathBuf::from(name))
    })
}

// The generic common::Dir uses canonicalize internally. Merely enabling
// canonicalize must not turn its path-only fallback into a purported native
// directory handle. Keep the existing unsupported fd-backed Dir boundary.
pub struct Dir(!);

impl Dir {
    pub fn open(_: &Path, _: &OpenOptions) -> io::Result<Self> { unsupported() }
    pub fn open_for_traversal(_: &Path) -> io::Result<Self> { unsupported() }
    pub fn duplicate(&self) -> io::Result<Self> { self.0 }
    pub fn open_file(&self, _: &Path, _: &OpenOptions) -> io::Result<File> { self.0 }
    pub fn self_metadata(&self) -> io::Result<FileAttr> { self.0 }
    pub fn remove_file(&self, _: &Path) -> io::Result<()> { self.0 }
    pub fn rename(&self, _: &Path, _: &Self, _: &Path) -> io::Result<()> { self.0 }
    pub fn create_dir(&self, _: &Path) -> io::Result<()> { self.0 }
    pub fn open_dir(&self, _: &Path, _: &OpenOptions) -> io::Result<Self> { self.0 }
    pub fn remove_dir(&self, _: &Path) -> io::Result<()> { self.0 }
    pub fn metadata(&self, _: &Path) -> io::Result<FileAttr> { self.0 }
    pub fn symlink_metadata(&self, _: &Path) -> io::Result<FileAttr> { self.0 }
}

impl fmt::Debug for Dir {
    fn fmt(&self, _: &mut fmt::Formatter<'_>) -> fmt::Result { self.0 }
}
