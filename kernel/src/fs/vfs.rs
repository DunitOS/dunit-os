use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;
use alloc::sync::Arc;
use crate::sync::SpinLock;
pub type Backend = Arc<SpinLock<dyn FileSystem>>;
use core::ops::{Deref, DerefMut};
#[cfg(target_arch = "x86_64")]
use core::sync::atomic::{AtomicBool, Ordering};

#[cfg(target_arch = "x86_64")]
use super::{memfs::MemFs, root};
use super::root::ROOT_MEMFS;

// Applications (/app/*), desktop assets (/assets/**) and the DWM system config
// tree (/system/share/dwm/**) are NO LONGER embedded in the kernel via
// `include_bytes!`. They ship in a Limine-loaded initrd archive (tools/
// pack_initrd.py -> kernel/src/initrd.rs); `init()` below populates the root
// MemFS from `crate::initrd::get_initrd().entries()`, so the kernel knows no app
// or asset name at compile time — every path comes from the archive at runtime.

pub use super::types::*;

pub(crate) struct OpenFile {
    fs: Backend,
    handle: FileHandle,
    closed: bool,
    #[cfg(target_arch = "x86_64")]
    writable_at_open: bool,
    #[cfg(target_arch = "x86_64")]
    append: AtomicBool,
}

impl OpenFile {
    fn open(fs: Backend, path: &str, flags: OpenFlags) -> Result<Self> {
        // ARM's admitted namespace is kernel-side read-only until the real
        // mutation/cache/task owners are ported. Reject *before* backend open,
        // otherwise CREATE/TRUNC could mutate despite having no write syscall.
        #[cfg(target_arch = "aarch64")]
        {
            if !flags.is_valid() { return Err(VfsError::InvalidPath); }
            if flags != OpenFlags::READ { return Err(VfsError::Unsupported); }
        }
        let fs_flags = OpenFlags::from_bits(flags.bits() & !OpenFlags::APPEND.bits());
        let handle = fs.lock().open(path, fs_flags)?;
        Ok(Self { fs, handle, closed: false,
            #[cfg(target_arch = "x86_64")]
            writable_at_open: flags.can_write(),
            #[cfg(target_arch = "x86_64")]
            append: AtomicBool::new(flags.append()),
        })
    }

    pub fn read(&self, buf: &mut [u8]) -> Result<usize> {
        self.fs.lock().read(self.handle, buf)
    }

    #[cfg(target_arch = "x86_64")]
    pub fn write(&self, buf: &[u8]) -> Result<usize> {
        // Fcntl can change APPEND status without changing the open-time
        // access mode. Reject a read-only write before an append seek can
        // mutate the real shared cursor. The backend still enforces its
        // own current ownership, access and file mutation rules.
        if !self.writable_at_open { return Err(VfsError::PermissionDenied); }
        let (old_id, written) = {
            let mut fs = self.fs.lock();
            let old_id = fs.cache_identity(self.handle);
            // The backend owns EOF selection and successful cursor commit
            // under this lock. Pre-seeking would leave a shared description
            // at EOF after an unsuccessful write (quota, I/O, immutable data).
            let written = if self.append.load(Ordering::Relaxed) {
                fs.append_write(self.handle, buf)?
            } else {
                fs.write(self.handle, buf)?
            };
            (old_id, written)
        };
        if let Some(id) = old_id {
            super::page_cache::invalidate_file(self.backend_ptr(), id);
        }
        Ok(written)
    }

    fn backend_ptr(&self) -> usize {
        Arc::as_ptr(&self.fs) as *const () as usize
    }

    pub fn mapping_info(&self) -> Result<(FileStat, Option<(usize, u64)>)> {
        let mut fs = self.fs.lock();
        let stat = fs.stat_handle(self.handle)?;
        let key = fs.cache_identity(self.handle).map(|id| (self.backend_ptr(), id));
        Ok((stat, key))
    }

    pub fn seek(&self, offset: i64, whence: u32) -> Result<u64> {
        self.fs.lock().seek(self.handle, offset, whence)
    }

    pub fn stat(&self) -> Result<FileStat> {
        self.fs.lock().stat_handle(self.handle)
    }

    #[cfg(target_arch = "x86_64")]
    pub fn fsync(&self) -> Result<()> {
        self.fs.lock().fsync(self.handle)
    }

    #[cfg(target_arch = "x86_64")]
    pub fn ftruncate(&self, len: u64) -> Result<()> {
        let old_id = {
            let mut fs = self.fs.lock();
            let old_id = fs.cache_identity(self.handle);
            fs.ftruncate_handle(self.handle, len)?;
            old_id
        };
        if let Some(id) = old_id {
            super::page_cache::invalidate_file(self.backend_ptr(), id);
        }
        Ok(())
    }

    /// Save and restore the description's cursor while holding its backend lock.
    pub fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<usize> {
        let offset = i64::try_from(offset).map_err(|_| VfsError::InvalidPath)?;
        let mut fs = self.fs.lock();
        let saved = fs.seek(self.handle, 0, 1)?;
        fs.seek(self.handle, offset, 0)?;
        let result = fs.read(self.handle, buf);
        fs.seek(self.handle, saved as i64, 0)?;
        result
    }
}

impl OpenFile {
    /// Called only by the actual final owner of this description. A
    /// backend consumes its handle before returning any final sync error.
    /// Drop must not try to close the same handle a second time.
    fn finish_close(mut self) -> Result<()> {
        self.closed = true;
        let result = self.fs.lock().close(self.handle);
        // The global descriptor was valid and has just been retired. Some
        // backends (DunitFS unlink) already invalidated their internal
        // handle; preserve successful logical close in that case, but
        // propagate genuine durability/mutation errors from a live handle.
        match result {
            Err(VfsError::InvalidDescriptor) => Ok(()),
            other => other,
        }
    }
}

impl Drop for OpenFile {
    fn drop(&mut self) {
        if !self.closed {
            let _ = self.fs.lock().close(self.handle);
        }
    }
}

/// A trusted private read-only file authority: pinned backend, exact
/// canonical name and actual open-file incarnation. Later opens cannot
/// consult the global namespace or adopt an unrelated replacement.
#[cfg(any(test, all(target_arch = "aarch64", feature = "arm-el0-probe")))]
pub(crate) struct ReadOnlyFileGrant {
    anchor: OpenFile,
    canonical: String,
    relative: String,
    identity: u64,
}

#[cfg(any(test, all(target_arch = "aarch64", feature = "arm-el0-probe")))]
impl ReadOnlyFileGrant {
    fn new(fs: Backend, relative: &str, canonical: &str) -> Result<Self> {
        let mut name = String::new();
        name.try_reserve_exact(canonical.len()).map_err(|_| VfsError::OutOfMemory)?;
        name.push_str(canonical);
        let mut local = String::new();
        local.try_reserve_exact(relative.len()).map_err(|_| VfsError::OutOfMemory)?;
        local.push_str(relative);
        let (anchor, identity) = Self::open_regular(fs, &local, None)?;
        Ok(Self { anchor, canonical: name, relative: local, identity })
    }

    /// Check kind and actual backend identity while the same backend is
    /// locked. Never open a device/directory or leave a rejected handle
    /// open. The ARM namespace is read-only; this also fails closed in a
    /// host test on an unrelated replacement in a mutable backend.
    fn open_regular(fs: Backend, relative: &str, expected: Option<u64>) -> Result<(OpenFile, u64)> {
        let (handle, identity) = {
            let mut backend = fs.lock();
            match backend.stat(relative)?.file_type {
                FileType::File => {}
                FileType::Directory => return Err(VfsError::IsADirectory),
                FileType::Device => return Err(VfsError::PermissionDenied),
            }
            let handle = backend.open(relative, OpenFlags::READ)?;
            let verified = (|| {
                if backend.stat_handle(handle)?.file_type != FileType::File {
                    return Err(VfsError::PermissionDenied);
                }
                let identity = backend.cache_identity(handle).ok_or(VfsError::Unsupported)?;
                if expected.is_some_and(|id| id != identity) {
                    return Err(VfsError::PermissionDenied);
                }
                Ok(identity)
            })();
            match verified {
                Ok(identity) => (handle, identity),
                Err(error) => {
                    backend.close(handle)?;
                    return Err(error);
                }
            }
        };
        Ok((OpenFile { fs, handle, closed: false,
            #[cfg(target_arch = "x86_64")]
            writable_at_open: false,
            #[cfg(target_arch = "x86_64")]
            append: AtomicBool::new(false),
        }, identity))
    }

    /// A user path is only a name for this already-authorized object. No
    /// lookup is performed for any unauthorized name (existing or missing).
    pub(crate) fn authorize(&self, cwd: &str, path: &str) -> Result<()> {
        let mut buffer = [0; 256];
        if normalize_path_into(path, cwd, &mut buffer)? == self.canonical {
            Ok(())
        } else {
            Err(VfsError::PermissionDenied)
        }
    }

    /// A genuinely independent backend description and cursor, not a global
    /// FD number. The pinned backend/anchor remain owned by this grant.
    pub(crate) fn reopen(&self) -> Result<Arc<OpenFile>> {
        let (file, _) = Self::open_regular(self.anchor.fs.clone(), &self.relative, Some(self.identity))?;
        Ok(Arc::new(file))
    }

    pub(crate) fn stat(&self) -> Result<FileStat> { self.anchor.stat() }
}

#[cfg(any(test, all(target_arch = "aarch64", feature = "arm-el0-probe")))]
pub(crate) fn grant_read_file(canonical: &str) -> Result<ReadOnlyFileGrant> {
    let mut buffer = [0; 256];
    let path = normalize_path_into(canonical, "/", &mut buffer)?;
    if path != canonical { return Err(VfsError::InvalidPath); }
    // Obtain the selected backend under the namespace guard, then do real
    // file admission without holding that guard across backend I/O.
    let (backend, relative) = get_vfs().ok_or(VfsError::IoError)?.resolve_normalized(path)?;
    ReadOnlyFileGrant::new(backend, relative, path)
}

/// Authority to read the immutable System root of a published v1 session.
/// This is not a namespace lookup: later aliases and unrelated mounts cannot
/// change which backend these reads use.
#[cfg(target_arch = "x86_64")]
#[derive(Clone)]
pub(crate) struct InstalledSystemOrigin(Backend);

#[cfg(target_arch = "x86_64")]
impl InstalledSystemOrigin {
    pub(crate) fn open_file(&self, relative_path: &str) -> Result<OpenFile> {
        OpenFile::open(self.0.clone(), relative_path, OpenFlags::READ)
    }
}

pub struct VirtualFileSystem {
    root_fs: Option<Backend>,
    #[cfg(target_arch = "x86_64")]
    installed_system: Option<InstalledSystemOrigin>,
    mounts: Vec<MountPoint>,
    open_files: BTreeMap<FileDescriptor, OpenFileEntry>,
    next_fd: FileDescriptor,
    pending_opens: FileDescriptor,
}

struct OpenFileEntry {
    file: Arc<OpenFile>,
    refs: usize,
}

#[derive(Clone, Copy)]
enum MountPathMode {
    Relative,
    /// Resolve a top-level alias into its identically named backend directory.
    /// The caller's normalized path already has that prefix; no join or extra
    /// allocation is needed.
    #[cfg(target_arch = "x86_64")]
    RetainTopLevel,
}

struct MountPoint {
    path: String,
    fs: Backend,
    path_mode: MountPathMode,
}

impl MountPoint {
    #[cfg(target_arch = "x86_64")]
    fn try_new(path: &str, fs: Backend, path_mode: MountPathMode) -> Result<Self> {
        let mut name = String::new();
        name.try_reserve_exact(path.len()).map_err(|_| VfsError::OutOfMemory)?;
        name.push_str(path);
        Ok(Self { path: name, fs, path_mode })
    }
}

impl VirtualFileSystem {
    #[cfg(all(target_arch = "x86_64", any(test, feature = "boot-smoke-tests")))]
    pub fn open_capability(&mut self, cwd: &str, path: &str, flags: OpenFlags) -> Result<alloc::sync::Arc<super::file_cap::FileCapability>> {
        let mut path_buffer = [0; 256];
        let (fs, relative) = self.resolve_path(path, cwd, &mut path_buffer)?;
        super::file_cap::FileCapability::open(fs, relative, flags)
    }
    pub fn new() -> Self {
        Self {
            root_fs: None,
            #[cfg(target_arch = "x86_64")]
            installed_system: None,
            mounts: Vec::new(),
            open_files: BTreeMap::new(),
            next_fd: 3,
            pending_opens: 0,
        }
    }

    pub fn mount(&mut self, path: &str, fs: Backend) -> Result<()> {
        if path == "/" {
            self.root_fs = Some(fs);
            return Ok(());
        }
        if !path.starts_with('/') || path.ends_with('/') || path.len() > 255 {
            return Err(VfsError::InvalidPath);
        }
        if self.mounts.iter().any(|mount| mount.path == path) {
            return Err(VfsError::AlreadyExists);
        }
        self.mounts.push(MountPoint {
            path: String::from(path),
            fs,
            path_mode: MountPathMode::Relative,
        });
        Ok(())
    }

    /// One BSP boot-time publication: both partitions were checked without
    /// the namespace lock. Keep /dev, and leave the archive pinned for kernel
    /// boot assets. No half-installed namespace on a recoverable failure.
    #[cfg(target_arch = "x86_64")]
    pub(super) fn publish_installed_root(&mut self, system: Backend, data: Backend) -> Result<()> {
        if self.root_fs.is_none() || !self.open_files.is_empty() || self.pending_opens != 0
            || self.mounts.iter().any(|mount| mount.path != "/dev")
        {
            return Err(VfsError::Busy);
        }
        self.mounts.try_reserve(2).map_err(|_| VfsError::IoError)?;
        let mut persist = String::new();
        let mut tmp = String::new();
        persist.try_reserve_exact(8).map_err(|_| VfsError::IoError)?;
        tmp.try_reserve_exact(4).map_err(|_| VfsError::IoError)?;
        persist.push_str("/persist");
        tmp.push_str("/tmp");
        let volatile_tmp = Arc::try_new(SpinLock::new(MemFs::without_base_dirs()))
            .map_err(|_| VfsError::IoError)?;
        self.root_fs = Some(system);
        self.mounts.push(MountPoint { path: persist, fs: data, path_mode: MountPathMode::Relative });
        self.mounts.push(MountPoint { path: tmp, fs: volatile_tmp, path_mode: MountPathMode::Relative });
        Ok(())
    }

    /// Publish the installed session in one operation after its disk Data
    /// anchors and its prepared, unprivileged init have both been validated.
    /// All persistent names share one backend; /run and /tmp are independent.
    #[cfg(target_arch = "x86_64")]
    pub(super) fn publish_installed_session(&mut self, system: Backend, data: Backend) -> Result<()> {
        if self.root_fs.is_none() || self.installed_system.is_some()
            || !self.open_files.is_empty() || self.pending_opens != 0
            || self.mounts.iter().any(|mount| mount.path != "/dev")
        {
            return Err(VfsError::Busy);
        }
        let tmp = Arc::try_new(SpinLock::new(MemFs::without_base_dirs()))
            .map_err(|_| VfsError::OutOfMemory)?;
        let run = Arc::try_new(SpinLock::new(MemFs::without_base_dirs()))
            .map_err(|_| VfsError::OutOfMemory)?;
        use MountPathMode::{Relative, RetainTopLevel};
        let mounts = [
            MountPoint::try_new("/persist", data.clone(), Relative)?,
            MountPoint::try_new("/users", data.clone(), RetainTopLevel)?,
            MountPoint::try_new("/var", data, RetainTopLevel)?,
            MountPoint::try_new("/run", run, Relative)?,
            MountPoint::try_new("/tmp", tmp, Relative)?,
        ];
        self.mounts.try_reserve_exact(mounts.len()).map_err(|_| VfsError::OutOfMemory)?;
        // The caller supplies the verified, sealed System backend. Retain
        // its provenance in the same no-fail publication as the namespace.
        self.installed_system = Some(InstalledSystemOrigin(system.clone()));
        self.root_fs = Some(system);
        self.mounts.extend(mounts);
        Ok(())
    }

    #[cfg(target_arch = "x86_64")]
    pub(crate) fn pin_installed_system(&self) -> Result<InstalledSystemOrigin> {
        self.installed_system.clone().ok_or(VfsError::NotFound)
    }

    fn resolve_path<'a>(
        &self,
        path: &str,
        cwd: &str,
        buffer: &'a mut [u8; 256],
    ) -> Result<(Backend, &'a str)> {
        self.resolve_normalized(normalize_path_into(path, cwd, buffer)?)
    }

    fn resolve_normalized<'a>(&self, normalized: &'a str) -> Result<(Backend, &'a str)> {
        let mut selected: Option<&MountPoint> = None;
        for mount in &self.mounts {
            let exact = normalized == mount.path;
            let child = normalized.starts_with(&mount.path)
                && normalized.as_bytes().get(mount.path.len()) == Some(&b'/');
            if (exact || child)
                && selected
                    .map(|current| mount.path.len() > current.path.len())
                    .unwrap_or(true)
            {
                selected = Some(mount);
            }
        }
        let (fs, relative) = if let Some(mount) = selected {
            let relative = match mount.path_mode {
                MountPathMode::Relative => normalized[mount.path.len()..].trim_start_matches('/'),
                #[cfg(target_arch = "x86_64")]
                MountPathMode::RetainTopLevel => normalized.trim_start_matches('/'),
            };
            (mount.fs.clone(), relative)
        } else {
            (
                self.root_fs.clone().ok_or(VfsError::NotFound)?,
                normalized.trim_start_matches('/'),
            )
        };

        Ok((fs, relative))
    }

    pub fn open_at(&mut self, cwd: &str, path: &str, flags: OpenFlags) -> Result<FileDescriptor> {
        let mut path_buffer = [0; 256];
        let (fs, relative_path) = self.resolve_path(path, cwd, &mut path_buffer)?;
        self.reserve_open()?;
        self.finish_open(OpenFile::open(fs, relative_path, flags).map(Arc::new))
    }

    fn reserve_open(&mut self) -> Result<()> {
        // Reserve capacity before create/truncate without consuming an ID on error.
        self.next_fd.checked_add(self.pending_opens)
            .and_then(|last| last.checked_add(1)).ok_or(VfsError::IoError)?;
        self.pending_opens += 1;
        Ok(())
    }

    fn finish_open(&mut self, file: Result<Arc<OpenFile>>) -> Result<FileDescriptor> {
        self.pending_opens -= 1;
        let file = file?;
        let fd = self.next_fd;
        self.next_fd += 1;
        self.open_files.insert(fd, OpenFileEntry { file, refs: 1 });
        Ok(fd)
    }

    pub fn open(&mut self, path: &str, flags: OpenFlags) -> Result<FileDescriptor> {
        self.open_at("/", path, flags)
    }

    fn file(&self, fd: FileDescriptor) -> Result<&Arc<OpenFile>> {
        self.open_files.get(&fd).map(|entry| &entry.file).ok_or(VfsError::InvalidDescriptor)
    }

    pub fn read(&mut self, fd: FileDescriptor, buf: &mut [u8]) -> Result<usize> {
        self.file(fd)?.read(buf)
    }

    #[cfg(target_arch = "x86_64")]
    pub fn write(&mut self, fd: FileDescriptor, buf: &[u8]) -> Result<usize> {
        self.file(fd)?.write(buf)
    }

    pub fn fstat(&mut self, fd: FileDescriptor) -> Result<FileStat> {
        self.file(fd)?.stat()
    }

    /// Each process owns one reference per distinct open description; dup fds
    /// in that process are counted by its fd table. Child inheritance retains.
    pub fn retain(&mut self, fd: FileDescriptor) -> Result<()> {
        let file = self.open_files.get_mut(&fd).ok_or(VfsError::InvalidDescriptor)?;
        file.refs = file.refs.checked_add(1).ok_or(VfsError::IoError)?;
        Ok(())
    }
    pub fn close(&mut self, fd: FileDescriptor) -> Result<()> {
        finish_retired_file(self.retire_file(fd)?)
    }

    fn retire_file(&mut self, fd: FileDescriptor) -> Result<Option<OpenFileEntry>> {
        let entry = self.open_files.get_mut(&fd).ok_or(VfsError::InvalidDescriptor)?;
        entry.refs -= 1;
        Ok(if entry.refs == 0 { self.open_files.remove(&fd) } else { None })
    }

    #[cfg(target_arch = "x86_64")]
    pub fn set_append(&mut self, fd: FileDescriptor, append: bool) -> Result<()> {
        self.file(fd)?.append.store(append, Ordering::Relaxed);
        Ok(())
    }
    pub fn open_file_count(&self) -> usize {
        self.open_files.len()
    }

    pub fn readdir_at(&mut self, cwd: &str, path: &str) -> Result<Vec<DirEntry>> {
        let mut path_buffer = [0; 256];
        let (fs, relative_path) = self.resolve_path(path, cwd, &mut path_buffer)?;
        { let result = fs.lock().readdir(relative_path); result }
    }

    pub fn readdir_into_at(
        &mut self,
        cwd: &str,
        path: &str,
        entries: &mut [DirEntry],
    ) -> Result<usize> {
        let mut path_buffer = [0; 256];
        let (fs, relative_path) = self.resolve_path(path, cwd, &mut path_buffer)?;
        { let result = fs.lock().readdir_into(relative_path, entries); result }
    }

    #[cfg(target_arch = "x86_64")]
    pub fn create_at(&mut self, cwd: &str, path: &str) -> Result<()> {
        let mut path_buffer = [0; 256];
        let (fs, relative_path) = self.resolve_path(path, cwd, &mut path_buffer)?;
        { let result = fs.lock().create(relative_path); result }
    }

    #[cfg(target_arch = "x86_64")]
    pub fn mkdir_at(&mut self, cwd: &str, path: &str) -> Result<()> {
        let mut path_buffer = [0; 256];
        let (fs, relative_path) = self.resolve_path(path, cwd, &mut path_buffer)?;
        { let result = fs.lock().mkdir(relative_path); result }
    }

    #[cfg(target_arch = "x86_64")]
    pub fn remove_at(&mut self, cwd: &str, path: &str) -> Result<()> {
        let mut path_buffer = [0; 256];
        let (fs, relative_path) = self.resolve_path(path, cwd, &mut path_buffer)?;
        { let result = fs.lock().remove(relative_path); result }
    }

    #[cfg(target_arch = "x86_64")]
    pub fn remove_dir_at(&mut self, cwd: &str, path: &str) -> Result<()> {
        let mut path_buffer = [0; 256];
        let (fs, relative_path) = self.resolve_path(path, cwd, &mut path_buffer)?;
        { let result = fs.lock().remove_dir(relative_path); result }
    }

    #[cfg(target_arch = "x86_64")]
    pub fn rename_at(&mut self, cwd: &str, old: &str, new: &str) -> Result<()> {
        // Independent buffers keep both endpoint paths valid without allocation.
        let mut old_buffer = [0; 256];
        let mut new_buffer = [0; 256];
        let (old_fs, old_rel) = self.resolve_path(old, cwd, &mut old_buffer)?;
        let (new_fs, new_rel) = self.resolve_path(new, cwd, &mut new_buffer)?;
        if !Arc::ptr_eq(&old_fs, &new_fs) {
            return Err(VfsError::Unsupported);
        }
        { let result = old_fs.lock().rename(old_rel, new_rel); result }
    }

    #[cfg(target_arch = "x86_64")]
    pub fn truncate_at(&mut self, cwd: &str, path: &str) -> Result<()> {
        let mut path_buffer = [0; 256];
        let (fs, relative_path) = self.resolve_path(path, cwd, &mut path_buffer)?;
        { let result = fs.lock().truncate(relative_path); result }
    }

    pub fn stat_at(&mut self, cwd: &str, path: &str) -> Result<FileStat> {
        let mut path_buffer = [0; 256];
        let (fs, relative_path) = self.resolve_path(path, cwd, &mut path_buffer)?;
        { let result = fs.lock().stat(relative_path); result }
    }

    pub fn normalize_at(&self, cwd: &str, path: &str) -> Result<String> {
        normalize_path(path, cwd)
    }
}

impl Default for VirtualFileSystem {
    fn default() -> Self {
        Self::new()
    }
}

pub fn normalize_path(path: &str, cwd: &str) -> Result<String> {
    let mut buffer = [0u8; 256];
    let normalized = normalize_path_into(path, cwd, &mut buffer)?;
    Ok(String::from(normalized))
}

pub fn normalize_path_into<'a>(path: &str, cwd: &str, out: &'a mut [u8; 256]) -> Result<&'a str> {
    let mut len = 1;
    out[0] = b'/';

    if path.is_empty() {
        append_path_components(cwd, out, &mut len)?;
    } else if !path.starts_with('/') {
        append_path_components(cwd, out, &mut len)?;
        append_path_components(path, out, &mut len)?;
    } else {
        append_path_components(path, out, &mut len)?;
    }

    core::str::from_utf8(&out[..len]).map_err(|_| VfsError::InvalidPath)
}

fn append_path_components(path: &str, out: &mut [u8; 256], len: &mut usize) -> Result<()> {
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => pop_path_component(out, len),
            _ => push_path_component(part, out, len)?,
        }
    }

    Ok(())
}

fn push_path_component(part: &str, out: &mut [u8; 256], len: &mut usize) -> Result<()> {
    let part_bytes = part.as_bytes();
    let needs_slash = *len > 1;
    let required = part_bytes.len() + if needs_slash { 1 } else { 0 };

    if *len + required > out.len() {
        return Err(VfsError::InvalidPath);
    }

    if needs_slash {
        out[*len] = b'/';
        *len += 1;
    }

    out[*len..*len + part_bytes.len()].copy_from_slice(part_bytes);
    *len += part_bytes.len();
    Ok(())
}

fn pop_path_component(out: &[u8; 256], len: &mut usize) {
    if *len <= 1 {
        *len = 1;
        return;
    }

    let mut idx = *len - 1;
    while idx > 0 && out[idx] != b'/' {
        idx -= 1;
    }

    *len = if idx == 0 { 1 } else { idx };
}

// Native callers pin a description or resolve a backend under the namespace
// guard, then acquire the backend after releasing it. In-kernel namespace
// methods take locks in namespace -> backend order. VFS callers finish task
// snapshots before either acquisition, and
// hard IRQs defer task callbacks so they cannot reenter a filesystem.
static VFS_INSTANCE: SpinLock<Option<VirtualFileSystem>> = SpinLock::new(None);
pub struct VfsGuard(crate::sync::SpinLockGuard<'static, Option<VirtualFileSystem>>);
impl Deref for VfsGuard {
    type Target = VirtualFileSystem;
    fn deref(&self) -> &Self::Target { self.0.as_ref().expect("initialized VFS") }
}
impl DerefMut for VfsGuard {
    fn deref_mut(&mut self) -> &mut Self::Target { self.0.as_mut().expect("initialized VFS") }
}


#[cfg(target_arch = "x86_64")]
fn serial_log(msg: &str) {
    crate::serial::serial_write(msg);
}

pub fn init() -> Result<()> {
    #[cfg(target_arch = "x86_64")]
    serial_log("[VFS] init START\r\n");
    {
        let mut registry = VFS_INSTANCE.lock();
        if registry.is_some() { return Err(VfsError::AlreadyExists); }
        let mut vfs = VirtualFileSystem::new();
        #[cfg(target_arch = "x86_64")]
        let root = {
            let (root, has_archive) = root::prepare();
            if !has_archive {
                serial_log("[VFS] WARN: no initrd archive; /app and /assets are empty\r\n");
            }
            root
        };
        // ARM has already populated, validated and published this backend.
        // Reuse the Arc; never create a second root or a pretend /dev mount.
        #[cfg(target_arch = "aarch64")]
        let root = ROOT_MEMFS.get().cloned().ok_or(VfsError::NotFound)?;
        vfs.mount("/", root.clone())?;
        #[cfg(target_arch = "x86_64")]
        {
            vfs.mount("/dev", Arc::new(SpinLock::new(super::devfs::DevFs::new())))?;
            ROOT_MEMFS.set(root).map_err(|_| VfsError::AlreadyExists)?;
            serial_log("[MEMFS] mounted as /\r\n");
            serial_log("[DEVFS] mounted as /dev\r\n");
        }
        *registry = Some(vfs);
    }
    #[cfg(target_arch = "x86_64")]
    serial_log("[VFS] init OK\r\n");
    Ok(())
}

pub fn get_vfs() -> Option<VfsGuard> {
    let guard = VFS_INSTANCE.lock();
    if guard.is_some() { Some(VfsGuard(guard)) } else { None }
}

/// Pin the open description while holding the namespace. Callers perform I/O
/// after the guard is gone, so independent mounts can make progress.
pub(crate) fn pin_file(fd: FileDescriptor) -> Result<Arc<OpenFile>> {
    let namespace = get_vfs().ok_or(VfsError::IoError)?;
    Ok(namespace.file(fd)?.clone())
}

/// Only a synchronously unique open description can report its final
/// backend close result to this caller. A retained global owner or active
/// I/O/mapping pin keeps the real description alive and must not be forced
/// closed, even if this owner's namespace reference has been retired.
fn finish_retired_file(retired: Option<OpenFileEntry>) -> Result<()> {
    let Some(entry) = retired else { return Ok(()); };
    match Arc::try_unwrap(entry.file) {
        Ok(file) => file.finish_close(),
        Err(pinned) => {
            drop(pinned);
            Ok(())
        }
    }
}

pub(crate) fn close_fd(fd: FileDescriptor) -> Result<()> {
    let retired = {
        let mut namespace = get_vfs().ok_or(VfsError::IoError)?;
        namespace.retire_file(fd)?
    };
    // Final metadata flush and backend closure happen outside the
    // namespace lock. Even on error the numeric descriptor is consumed.
    finish_retired_file(retired)
}

pub(crate) fn open_path(cwd: &str, path: &str, flags: OpenFlags) -> Result<FileDescriptor> {
    let mut buffer = [0; 256];
    let normalized = normalize_path_into(path, cwd, &mut buffer)?;
    let (backend, relative) = {
        let mut namespace = get_vfs().ok_or(VfsError::IoError)?;
        let resolved = namespace.resolve_normalized(normalized)?;
        namespace.reserve_open()?;
        resolved
    };
    let file = OpenFile::open(backend, relative, flags).map(Arc::new);
    get_vfs().expect("VFS stays initialized after an open reservation").finish_open(file)
}

/// Use a normalized path on the mount selected under the namespace lock.
fn on_path_inner<T>(
    normalized: &str,
    operation: impl FnOnce(&mut dyn FileSystem, &str) -> Result<T>,
) -> Result<T> {
    let (backend, relative) = get_vfs().ok_or(VfsError::IoError)?.resolve_normalized(normalized)?;
    let result = operation(&mut *backend.lock(), relative);
    result
}

#[cfg(target_arch = "x86_64")]
pub(crate) fn on_path<T>(
    normalized: &str,
    operation: impl FnOnce(&mut dyn FileSystem, &str) -> Result<T>,
) -> Result<T> {
    on_path_inner(normalized, operation)
}

pub(crate) fn stat_path(normalized: &str) -> Result<FileStat> {
    on_path_inner(normalized, |fs, path| fs.stat(path))
}

#[cfg(target_arch = "x86_64")]
pub(crate) fn rename_path(old: &str, new: &str) -> Result<()> {
    let (backend, old, new) = {
        let namespace = get_vfs().ok_or(VfsError::IoError)?;
        let (old_backend, old) = namespace.resolve_normalized(old)?;
        let (new_backend, new) = namespace.resolve_normalized(new)?;
        if !Arc::ptr_eq(&old_backend, &new_backend) {
            return Err(VfsError::Unsupported);
        }
        (old_backend, old, new)
    };
    let result = backend.lock().rename(old, new);
    result
}

/// Pin provenance while the namespace lock is held, not during file I/O.
#[cfg(target_arch = "x86_64")]
pub(crate) fn pin_installed_system() -> Result<InstalledSystemOrigin> {
    get_vfs().ok_or(VfsError::IoError)?.pin_installed_system()
}

pub(crate) fn open_kernel_file(cwd: &str, path: &str) -> Result<OpenFile> {
    let mut buffer = [0; 256];
    let normalized = normalize_path_into(path, cwd, &mut buffer)?;
    let (backend, relative) = get_vfs().ok_or(VfsError::IoError)?.resolve_normalized(normalized)?;
    OpenFile::open(backend, relative, OpenFlags::READ)
}

/// Snapshot one regular open incarnation; never open a Device as an executable.
pub(crate) fn read_exec_image(
    cwd: &str, path: &str, max_bytes: usize,
) -> Result<(String, Vec<u8>)> {
    let mut normalized = [0; 256];
    let path = normalize_path_into(path, cwd, &mut normalized)?;
    let mut record_path = String::new();
    record_path.try_reserve_exact(path.len()).map_err(|_| VfsError::OutOfMemory)?;
    record_path.push_str(path);
    let (backend, relative) = get_vfs().ok_or(VfsError::IoError)?.resolve_normalized(path)?;
    let handle = {
        let mut fs = backend.lock();
        match fs.stat(relative)?.file_type {
            FileType::File => fs.open(relative, OpenFlags::READ)?,
            FileType::Directory => return Err(VfsError::IsADirectory),
            FileType::Device => return Err(VfsError::PermissionDenied),
        }
    };
    let file = OpenFile { fs: backend, handle, closed: false,
        #[cfg(target_arch = "x86_64")]
        writable_at_open: false,
        #[cfg(target_arch = "x86_64")]
        append: AtomicBool::new(false),
    };
    let first = file.stat()?;
    if first.file_type != FileType::File {
        return Err(VfsError::PermissionDenied);
    }
    if first.size > max_bytes {
        return Err(VfsError::FileTooBig);
    }
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(first.size).map_err(|_| VfsError::OutOfMemory)?;
    bytes.resize(first.size, 0);
    {
        // A writer cannot change the image between chunks. The namespace and
        // process registry are not held, nor is there allocation under this guard.
        let mut fs = file.fs.lock();
        let checked = fs.stat_handle(file.handle)?;
        if checked.file_type != FileType::File || checked.size != first.size {
            return Err(VfsError::Busy);
        }
        let mut read = 0;
        while read < bytes.len() {
            let end = bytes.len().min(read + 32 * 1024);
            let n = fs.read(file.handle, &mut bytes[read..end])?;
            if n == 0 || n > end - read {
                return Err(VfsError::IoError);
            }
            read += n;
        }
    }
    Ok((record_path, bytes))
}

#[cfg(target_arch = "x86_64")]
pub fn open_capability(
    cwd: &str,
    path: &str,
    flags: OpenFlags,
) -> Result<Arc<super::file_cap::FileCapability>> {
    let mut path_buffer = [0; 256];
    let normalized = normalize_path_into(path, cwd, &mut path_buffer)?;
    let (backend, relative) = get_vfs().ok_or(VfsError::IoError)?.resolve_normalized(normalized)?;
    // The resolved path lives in caller scratch and the backend Arc pins the
    // mount selected by this lookup. Backend I/O needs no namespace lock.
    super::file_cap::FileCapability::open(backend, relative, flags)
}

pub fn static_file(path: &str) -> Option<&'static [u8]> {
    ROOT_MEMFS.get()?.lock().static_file(path)
}

#[cfg(target_arch = "x86_64")]
pub fn register_device_node(path: &str) {
    if let Some(root) = ROOT_MEMFS.get() { root.lock().add_device(path); }
}

pub fn root_memfs_stats() -> crate::fs::memfs::MemFsStats {
    ROOT_MEMFS.get().expect("root filesystem initialized").lock().stats()
}

/// Boot smoke test (feature `boot-smoke-tests`) exercising the M4 structural
/// FS syscalls at the VFS layer: mkdir, create, rename (file + directory
/// subtree re-home), unlink, the error paths (AlreadyExists / NotFound /
/// IsADirectory) and the read-only guard on `MemData::Static` asset entries.
/// Returns true only if every step behaves as expected.
#[cfg(all(target_arch = "x86_64", feature = "boot-smoke-tests"))]
pub fn run_fs_mutation_smoke() -> bool {
    fn expect(cond: bool, msg: &str) -> bool {
        if !cond {
            serial_log("[FS-SMOKE] FAIL: ");
            serial_log(msg);
            serial_log("\r\n");
        }
        cond
    }

    let mut vfs = match get_vfs() {
        Some(vfs) => vfs,
        None => return false,
    };
    let root = "/";
    let mut ok = true;

    // Happy path: mkdir under the writable /tmp tree.
    ok &= expect(vfs.mkdir_at(root, "/tmp/fs_smoke").is_ok(), "mkdir /tmp/fs_smoke");
    ok &= expect(
        vfs.mkdir_at(root, "/tmp/fs_smoke") == Err(VfsError::AlreadyExists),
        "mkdir duplicate -> AlreadyExists",
    );

    // Create a file, rename it, verify the old name is gone and new present.
    ok &= expect(vfs.create_at(root, "/tmp/fs_smoke/a.txt").is_ok(), "create a.txt");
    ok &= expect(
        vfs.rename_at(root, "/tmp/fs_smoke/a.txt", "/tmp/fs_smoke/b.txt").is_ok(),
        "rename a.txt -> b.txt",
    );
    ok &= expect(
        vfs.stat_at(root, "/tmp/fs_smoke/a.txt") == Err(VfsError::NotFound),
        "old name gone",
    );
    ok &= expect(vfs.stat_at(root, "/tmp/fs_smoke/b.txt").is_ok(), "new name present");

    // Rename the directory; its descendant file must be re-homed with it.
    ok &= expect(
        vfs.rename_at(root, "/tmp/fs_smoke", "/tmp/fs_smoke2").is_ok(),
        "rename dir -> fs_smoke2",
    );
    ok &= expect(
        vfs.stat_at(root, "/tmp/fs_smoke2/b.txt").is_ok(),
        "descendant re-homed",
    );

    // Unlink the file; a directory cannot be unlinked.
    ok &= expect(vfs.remove_at(root, "/tmp/fs_smoke2/b.txt").is_ok(), "unlink b.txt");
    ok &= expect(
        vfs.stat_at(root, "/tmp/fs_smoke2/b.txt") == Err(VfsError::NotFound),
        "b.txt gone after unlink",
    );
    ok &= expect(
        vfs.remove_at(root, "/tmp/fs_smoke2") == Err(VfsError::IsADirectory),
        "unlink dir -> IsADirectory",
    );

    // Read-only guard: a Static asset entry must reject remove and rename.
    const ASSET: &str = "/assets/fonts/DejaVuSans.ttf";
    ok &= expect(
        vfs.remove_at(root, ASSET) == Err(VfsError::PermissionDenied),
        "remove static asset -> PermissionDenied",
    );
    ok &= expect(
        vfs.rename_at(root, ASSET, "/tmp/stolen.ttf") == Err(VfsError::PermissionDenied),
        "rename static asset -> PermissionDenied",
    );

    ok &= expect(run_backend_ownership_smoke().is_ok(), "backend ownership/close lifetime");
    if ok { serial_log("[VFS-OWNERSHIP] namespace drop, unlink, pinned I/O and final close OK\r\n"); }

    ok
}

/// Open descriptions must keep their backend alive after namespace destruction.
#[cfg(all(target_arch = "x86_64", feature = "boot-smoke-tests"))]
fn run_backend_ownership_smoke() -> Result<()> {
    fn require_shared<T: Send + Sync>() {}
    require_shared::<super::file_cap::FileCapability>();
    require_shared::<VirtualFileSystem>();
    let root = Arc::new(SpinLock::new(MemFs::empty()));
    root.lock().add_file("/tmp/owned", alloc::vec![1, 2, 3, 4]);
    let weak = Arc::downgrade(&root);
    let mut namespace = VirtualFileSystem::new();
    namespace.mount("/", root.clone())?;
    let cap = namespace.open_capability("/", "/tmp/owned", OpenFlags::READ_WRITE)?;
    let fd = namespace.open_at("/", "/tmp/owned", OpenFlags::READ)?;
    namespace.next_fd = FileDescriptor::MAX - 1;
    namespace.reserve_open()?;
    let truncate = OpenFlags::from_bits(OpenFlags::WRITE.bits() | OpenFlags::TRUNC.bits());
    if namespace.open_at("/", "/tmp/owned", truncate) != Err(VfsError::IoError)
        || namespace.fstat(fd)?.size != 4
        || namespace.finish_open(Err(VfsError::NotFound)) != Err(VfsError::NotFound)
    {
        return Err(VfsError::IoError);
    }
    let last = namespace.open_at("/", "/tmp/owned", OpenFlags::READ)?;
    if last != FileDescriptor::MAX - 1
        || namespace.open_at("/", "/tmp/owned", OpenFlags::READ) != Err(VfsError::IoError)
    {
        return Err(VfsError::IoError);
    }
    namespace.close(last)?;
    if root.lock().stats().open_handles != 2 { return Err(VfsError::IoError); }
    let file = namespace.file(fd)?.clone();
    namespace.close(fd)?;
    if namespace.fstat(fd) != Err(VfsError::InvalidDescriptor) {
        return Err(VfsError::IoError);
    }
    drop(namespace);
    drop(root);
    cap.remove()?;
    if cap.write_at(0, b"live")? != 4 { return Err(VfsError::IoError); }
    let mut bytes = [0; 4];
    if file.read(&mut bytes)? != 4 || &bytes != b"live" { return Err(VfsError::IoError); }
    drop(cap);
    if weak.upgrade().ok_or(VfsError::IoError)?.lock().stats().open_handles != 1 {
        return Err(VfsError::IoError);
    }
    drop(file);
    if weak.upgrade().is_some() { return Err(VfsError::IoError); }
    Ok(())
}


#[cfg(test)]
mod private_read_grant_tests {
    use super::*;
    #[test]
    fn exact_grant_has_independent_real_cursors_and_rejects_replaced_incarnation() {
        let root = Arc::new(SpinLock::new(MemFs::new()));
        root.lock().mkdir("/work").unwrap();
        root.lock().add_file("/work/data", b"0123456789".to_vec());
        root.lock().add_file("/work/secret", b"ungranted".to_vec());
        let backend: Backend = root.clone();
        let grant = ReadOnlyFileGrant::new(backend, "/work/data", "/work/data").unwrap();
        assert_eq!(root.lock().stats().open_handles, 1);
        assert_eq!(grant.authorize("/work", "./data"), Ok(()));
        assert_eq!(grant.authorize("/work", "../work//data"), Ok(()));
        assert_eq!(grant.authorize("/work", "secret"), Err(VfsError::PermissionDenied));
        assert_eq!(grant.authorize("/work", "missing"), Err(VfsError::PermissionDenied));
        let a = grant.reopen().unwrap();
        let b = grant.reopen().unwrap();
        assert_eq!(root.lock().stats().open_handles, 3);
        assert_eq!(grant.stat().unwrap(), FileStat { file_type: FileType::File, size: 10 });
        let mut bytes = [0; 2];
        assert_eq!(a.read(&mut bytes), Ok(2));
        assert_eq!(&bytes, b"01");
        assert_eq!(a.seek(6, 0), Ok(6));
        assert_eq!(b.read(&mut bytes), Ok(2));
        assert_eq!(&bytes, b"01");
        assert_eq!(a.read(&mut bytes), Ok(2));
        assert_eq!(&bytes, b"67");
        drop(a);
        drop(b);
        assert_eq!(root.lock().stats().open_handles, 1);
        // Existing live anchor stays attached to the original real object.
        root.lock().rename("/work/data", "/work/old").unwrap();
        root.lock().add_file("/work/data", b"replacement".to_vec());
        assert!(matches!(grant.reopen(), Err(VfsError::PermissionDenied)));
        assert_eq!(grant.stat().unwrap().size, 10);
        assert_eq!(root.lock().stats().open_handles, 1);
        drop(grant);
        assert_eq!(root.lock().stats().open_handles, 0);
    }
    #[test]
    fn read_grant_aliases_retain_the_open_description_until_last_slot() {
        use crate::descriptor_slots::{DescriptorBinding, DescriptorSlot, DescriptorSlots, DupDestination};
        struct Entry { binding: u64, file: Arc<OpenFile> }
        impl DescriptorBinding for Entry {
            fn binding(&self) -> u64 { self.binding }
            fn set_binding(&mut self, id: u64) { self.binding = id; }
        }
        let root = Arc::new(SpinLock::new(MemFs::new()));
        root.lock().mkdir("/work").unwrap();
        root.lock().add_file("/work/data", b"0123456789".to_vec());
        let grant = ReadOnlyFileGrant::new(root.clone(), "/work/data", "/work/data").unwrap();
        let mut slots = DescriptorSlots::new();
        for fd in [3,4] {
            assert!(slots.install(DescriptorSlot::new(fd).unwrap(), Entry {
                binding: 0, file: grant.reopen().unwrap(),
            }).is_none());
        }
        assert_eq!(root.lock().stats().open_handles, 3); // anchor + two actual opens
        let mut bytes=[0;2];
        assert_eq!(slots.get(&3).unwrap().file.read(&mut bytes), Ok(2));
        assert_eq!(&bytes,b"01");
        assert_eq!(slots.get(&4).unwrap().file.seek(0,1), Ok(0));
        let prior=slots.get(&4).unwrap().binding;
        let DupDestination::Install(slot)=slots.dup_destination(3,Some(4),3..7).unwrap() else { panic!("expected replacement") };
        let alias=slots.get(&3).unwrap().file.clone();
        let displaced=slots.install(slot, Entry { binding:0, file:alias }).unwrap();
        assert_eq!(displaced.binding,prior);
        assert!(slots.get_matching(4,prior).is_none());
        assert_eq!(root.lock().stats().open_handles,3);
        drop(displaced);
        assert_eq!(root.lock().stats().open_handles,2); // replacement really closes independent handle
        drop(slots.remove(&3));
        assert_eq!(root.lock().stats().open_handles,2); // alias retains actual backend
        assert_eq!(slots.get(&4).unwrap().file.read(&mut bytes),Ok(2));
        assert_eq!(&bytes,b"23");
        drop(slots.remove(&4));
        assert_eq!(root.lock().stats().open_handles,1); // only anchor remains
        drop(grant);
        assert_eq!(root.lock().stats().open_handles,0);
    }

    #[test]
    fn grant_rejects_directory_or_device_before_open() {
        let root = Arc::new(SpinLock::new(MemFs::new()));
        root.lock().mkdir("/work").unwrap();
        root.lock().add_device("/dev/grant-test");
        let backend: Backend = root.clone();
        assert!(matches!(ReadOnlyFileGrant::new(backend.clone(), "/work", "/work"), Err(VfsError::IsADirectory)));
        assert!(matches!(ReadOnlyFileGrant::new(backend, "/dev/grant-test", "/dev/grant-test"), Err(VfsError::PermissionDenied)));
        assert_eq!(root.lock().stats().open_handles, 0);
    }
}

#[cfg(all(test, target_arch = "x86_64"))]
mod open_description_tests {
    use super::*;

    #[test]
    fn writable_append_failure_keeps_live_cursor_and_raw_append_is_preserved() {
        let root = Arc::new(SpinLock::new(MemFs::new()));
        root.lock().mkdir("/work").unwrap();
        root.lock().add_static_file("/work/immutable", b"0123456789");
        root.lock().add_file("/work/bounded", b"ABCDEFGH".to_vec());
        let mut vfs = VirtualFileSystem::new();
        vfs.mount("/", root.clone()).unwrap();

        // The backend may grant a writable handle to static data but refuse
        // actual mutation; a dynamic append flag must not pre-position it.
        let fd = vfs.open_at("/", "/work/immutable", OpenFlags::READ_WRITE).unwrap();
        let file = vfs.file(fd).unwrap().clone();
        let alias = file.clone();
        let identity = file.mapping_info().unwrap().1;
        vfs.set_append(fd, true).unwrap();
        assert_eq!(file.seek(2, 0), Ok(2));
        assert_eq!(alias.write(b"x"), Err(VfsError::PermissionDenied));
        assert_eq!(file.seek(0, 1), Ok(2));
        assert_eq!(file.mapping_info().unwrap().1, identity);
        let mut prefix = [0; 2];
        assert_eq!(alias.read(&mut prefix), Ok(2));
        assert_eq!(&prefix, b"23");
        drop(alias);
        drop(file);
        vfs.close(fd).unwrap();

        let fd = vfs.open_at("/", "/work/bounded", OpenFlags::READ_WRITE).unwrap();
        let file = vfs.file(fd).unwrap().clone();
        let alias = file.clone();
        const CAP: u64 = 16 * 1024 * 1024;
        assert_eq!(file.ftruncate(CAP), Ok(()));
        assert_eq!(file.seek(3, 0), Ok(3));
        vfs.set_append(fd, true).unwrap();
        let identity = file.mapping_info().unwrap().1;
        assert_eq!(alias.write(b"x"), Err(VfsError::FileTooBig));
        assert_eq!(file.seek(0, 1), Ok(3));
        assert_eq!(file.stat().unwrap().size, CAP as usize);
        assert_eq!(file.mapping_info().unwrap().1, identity);
        assert_eq!(alias.read(&mut prefix), Ok(2));
        assert_eq!(&prefix, b"DE");
        assert_eq!(file.ftruncate(8), Ok(()));
        assert_eq!(file.seek(0, 1), Ok(5));
        assert_eq!(alias.write(b"IJ"), Ok(2));
        assert_eq!(file.seek(0, 1), Ok(10));
        drop(alias);
        drop(file);
        vfs.close(fd).unwrap();

        // The same backend operation still respects a raw handle's own
        // APPEND open flag even without the VFS dynamic status path.
        let flags = OpenFlags::from_bits(OpenFlags::WRITE.bits() | OpenFlags::APPEND.bits());
        let handle = root.lock().open("/work/bounded", flags).unwrap();
        assert_eq!(root.lock().seek(handle, 0, 0), Ok(0));
        assert_eq!(root.lock().write(handle, b"KL"), Ok(2));
        assert_eq!(root.lock().seek(handle, 0, 1), Ok(12));
        root.lock().close(handle).unwrap();
        let read = OpenFile::open(root.clone(), "/work/bounded", OpenFlags::READ).unwrap();
        let mut data = [0; 12];
        assert_eq!(read.read(&mut data), Ok(12));
        assert_eq!(&data, b"ABCDEFGHIJKL");
        drop(read);
        assert_eq!(root.lock().stats().open_handles, 0);
    }

    #[test]
    fn readonly_append_status_cannot_move_shared_cursor_on_denied_write() {
        let root = Arc::new(SpinLock::new(MemFs::new()));
        root.lock().mkdir("/work").unwrap();
        root.lock().add_file("/work/data", b"0123456789".to_vec());
        let mut vfs = VirtualFileSystem::new();
        vfs.mount("/", root.clone()).unwrap();
        let fd = vfs.open_at("/", "/work/data", OpenFlags::READ).unwrap();
        let read = vfs.file(fd).unwrap().clone();
        let alias = read.clone();
        assert_eq!(read.seek(2, 0), Ok(2));
        vfs.set_append(fd, true).unwrap();
        assert_eq!(alias.write(b"forbidden"), Err(VfsError::PermissionDenied));
        assert_eq!(read.seek(0, 1), Ok(2));
        assert_eq!(read.stat().unwrap().size, 10);
        let mut bytes=[0;2];
        assert_eq!(alias.read(&mut bytes), Ok(2));
        assert_eq!(&bytes,b"23");
        vfs.close(fd).unwrap();
        drop(alias);
        drop(read);
        assert_eq!(root.lock().stats().open_handles,0);
        // Actual writable append remains unchanged and is not inferred from
        // the descriptor's mutable status bits.
        let fd=vfs.open_at("/", "/work/data", OpenFlags::READ_WRITE).unwrap();
        let write=vfs.file(fd).unwrap().clone();
        vfs.set_append(fd,true).unwrap();
        assert_eq!(write.seek(0,0),Ok(0));
        assert_eq!(write.write(b"AB"),Ok(2));
        assert_eq!(write.seek(0,1),Ok(12));
        assert_eq!(write.read_at(10,&mut bytes),Ok(2));
        assert_eq!(&bytes,b"AB");
        drop(write);
        vfs.close(fd).unwrap();
        assert_eq!(root.lock().stats().open_handles,0);
    }
}
