// Only the native x86 kernel builds the private workspace backend. Other
// host MemFS harnesses remain unchanged; the dedicated policy harness
// includes it explicitly for tests.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[path = "owned_workspace.rs"]
pub(crate) mod owned_workspace;

use super::types::{
    DirEntry, FileHandle, FileStat, FileSystem, FileType, OpenFlags, PathAccess, Result, VfsError,
};
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicUsize, Ordering};

const BASE_DIRS: [&str; 8] = [
    "kernel", "proc", "app", "assets", "dev", "cfg", "usr", "tmp",
];

/// Upper bound on a single RAM-backed (Owned) file. MemFS data lives in the
/// kernel heap, so without a cap a userspace process that keeps appending can
/// exhaust the heap and abort the kernel. 16 MiB is far above any legitimate
/// temp/config file on this OS (persistent data goes to DunitFS, not here); a
/// write past it returns EFBIG instead of taking the system down.
const MAX_MEMFS_FILE_SIZE: usize = 16 * 1024 * 1024;

struct MemNode {
    version: u64,
    path: Option<Arc<str>>,
    open_count: usize,
    file_type: FileType,
    data: MemData,
}

enum MemData {
    Owned(Vec<u8>),
    Static(&'static [u8]),
}

impl MemData {
    fn as_slice(&self) -> &[u8] {
        match self {
            Self::Owned(data) => data.as_slice(),
            Self::Static(data) => data,
        }
    }

    fn len(&self) -> usize {
        self.as_slice().len()
    }

    fn clear(&mut self) -> Result<()> {
        match self {
            Self::Owned(data) => {
                data.clear();
                Ok(())
            }
            Self::Static(_) => Err(VfsError::PermissionDenied),
        }
    }

    fn resize(&mut self, len: usize) -> Result<()> {
        match self {
            Self::Owned(data) => {
                // Reserve before mutating bytes: a file-size cap alone cannot
                // guarantee the kernel heap has backing for this growth.
                if len > data.len() {
                    data.try_reserve(len - data.len()).map_err(|_| VfsError::OutOfMemory)?;
                }
                data.resize(len, 0);
                Ok(())
            }
            Self::Static(_) => Err(VfsError::PermissionDenied),
        }
    }

    fn write_at(&mut self, offset: usize, buf: &[u8]) -> Result<()> {
        match self {
            Self::Owned(data) => {
                data[offset..offset + buf.len()].copy_from_slice(buf);
                Ok(())
            }
            Self::Static(_) => Err(VfsError::PermissionDenied),
        }
    }
}

struct OpenMemHandle {
    node_id: usize,
    offset: usize,
    flags: OpenFlags,
}

pub struct MemFs {
    base_dirs: &'static [&'static str],
    // Node IDs preserve creation order for directory listings and stay valid
    // while an open description survives a rename or unlink.
    nodes: BTreeMap<usize, MemNode>,
    paths: BTreeMap<Arc<str>, usize>,
    boot_services_sealed: bool,
    next_handle: AtomicUsize,
    open_handles: BTreeMap<FileHandle, OpenMemHandle>,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct MemFsStats {
    pub files: u64,
    pub directories: u64,
    pub bytes: u64,
    pub open_handles: u64,
}

impl MemFs {
    pub const fn empty() -> Self {
        Self::with_dirs(&BASE_DIRS)
    }

    #[cfg(target_arch = "x86_64")]
    pub(super) const fn without_base_dirs() -> Self {
        Self::with_dirs(&[])
    }

    const fn with_dirs(base_dirs: &'static [&'static str]) -> Self {
        Self {
            base_dirs,
            nodes: BTreeMap::new(),
            paths: BTreeMap::new(),
            boot_services_sealed: false,
            next_handle: AtomicUsize::new(1),
            open_handles: BTreeMap::new(),
        }
    }

    pub fn new() -> Self {
        Self::empty()
    }

    pub fn with_base_tree() -> Self {
        Self::new()
    }

    /// Boot authority is resolved from these archive-backed namespaces.
    pub(super) fn boot_service_path(path: &str) -> bool {
        ["system/boot-services", "system/libexec"].iter().any(|prefix| {
            let path = Self::clean(path);
            path == *prefix || path.strip_prefix(prefix).is_some_and(|rest| rest.starts_with('/'))
        })
    }

    pub(super) fn seal_boot_services(&mut self) {
        self.boot_services_sealed = true;
    }

    fn check_boot_mutation(&self, path: &str) -> Result<()> {
        if self.boot_services_sealed && Self::boot_service_path(path) {
            Err(VfsError::PermissionDenied)
        } else {
            Ok(())
        }
    }

    fn check_boot_directory_move(&self, path: &str) -> Result<()> {
        self.check_boot_mutation(path)?;
        // Moving the ancestor would allow replacement at the trusted path.
        if self.boot_services_sealed && Self::clean(path) == "system" {
            return Err(VfsError::PermissionDenied);
        }
        Ok(())
    }

    pub fn add_file(&mut self, name: &str, data: Vec<u8>) {
        let _ = self.create(name);
        if let Some(id) = self.node_id(name) {
            let node = self.nodes.get_mut(&id).unwrap();
            node.data = MemData::Owned(data);
            node.version = node.version.wrapping_add(1);
        }
    }

    pub fn add_static_file(&mut self, name: &str, data: &'static [u8]) {
        let _ = self.create(name);
        if let Some(id) = self.node_id(name) {
            let node = self.nodes.get_mut(&id).unwrap();
            node.data = MemData::Static(data);
            node.version = node.version.wrapping_add(1);
        }
    }

    pub fn add_device(&mut self, name: &str) {
        let clean = Self::clean(name);
        if clean.is_empty() || !self.parent_exists(clean) {
            return;
        }

        if let Some(id) = self.node_id(clean) {
            let node = self.nodes.get_mut(&id).unwrap();
            node.file_type = FileType::Device;
            node.data = MemData::Owned(Vec::new());
            return;
        }

        self.insert_node(clean, FileType::Device);
    }

    pub fn static_file(&self, name: &str) -> Option<&'static [u8]> {
        let id = self.node_id(name)?;
        match self.nodes[&id].data {
            MemData::Static(data) => Some(data),
            MemData::Owned(_) => None,
        }
    }

    pub fn stats(&self) -> MemFsStats {
        let mut stats = MemFsStats {
            directories: self.base_dirs.len() as u64,
            ..MemFsStats::default()
        };
        for (_, node) in self.linked_nodes() {
            match node.file_type {
                FileType::File => {
                    stats.files += 1;
                    stats.bytes += node.data.len() as u64;
                }
                FileType::Directory => stats.directories += 1,
                FileType::Device => {}
            }
        }
        stats.open_handles = self.open_handles.len() as u64;
        stats
    }

    fn clean(path: &str) -> &str {
        path.trim_matches('/')
    }

    fn is_base_dir(&self, path: &str) -> bool {
        let clean = Self::clean(path);
        self.base_dirs.iter().any(|dir| clean == *dir)
    }

    fn node_id(&self, path: &str) -> Option<usize> {
        self.paths.get(Self::clean(path)).copied()
    }

    fn linked_nodes(&self) -> impl Iterator<Item = (&str, &MemNode)> {
        self.nodes
            .values()
            .filter_map(|node| Some((node.path.as_deref()?, node)))
    }

    fn insert_node(&mut self, path: &str, file_type: FileType) -> usize {
        let id = self.next_handle.fetch_add(1, Ordering::SeqCst);
        let path = Arc::<str>::from(path);
        self.paths.insert(Arc::clone(&path), id);
        self.nodes.insert(id, MemNode {
            version: 1,
            path: Some(path),
            open_count: 0,
            file_type,
            data: MemData::Owned(Vec::new()),
        });
        id
    }

    fn create_node(&mut self, path: &str, file_type: FileType) -> Result<usize> {
        self.check_boot_mutation(path)?;
        let clean = Self::clean(path);
        if clean.is_empty() {
            return Err(VfsError::InvalidPath);
        }
        if self.node_type(clean).is_some() {
            return Err(VfsError::AlreadyExists);
        }
        if !self.parent_exists(clean) {
            return Err(VfsError::NotFound);
        }
        Ok(self.insert_node(clean, file_type))
    }

    fn unlink_node(&mut self, id: usize, path: &str) {
        self.paths.remove(path);
        let node = self.nodes.get_mut(&id).unwrap();
        if node.open_count == 0 {
            self.nodes.remove(&id);
        } else {
            node.path = None;
        }
    }

    fn move_path(
        paths: &mut BTreeMap<Arc<str>, usize>,
        id: usize,
        node: &mut MemNode,
        path: Arc<str>,
    ) {
        let old = node.path.replace(Arc::clone(&path)).unwrap();
        paths.remove(old.as_ref());
        paths.insert(path, id);
    }

    fn node_type(&self, path: &str) -> Option<FileType> {
        let clean = Self::clean(path);
        if clean.is_empty() || self.is_base_dir(clean) {
            return Some(FileType::Directory);
        }
        self.node_id(clean).map(|id| self.nodes[&id].file_type)
    }

    fn parent_path(path: &str) -> &str {
        match Self::clean(path).rfind('/') {
            Some(idx) => &Self::clean(path)[..idx],
            None => "",
        }
    }

    fn basename(path: &str) -> &str {
        match Self::clean(path).rfind('/') {
            Some(idx) => &Self::clean(path)[idx + 1..],
            None => Self::clean(path),
        }
    }

    fn parent_exists(&self, path: &str) -> bool {
        self.node_type(Self::parent_path(path)) == Some(FileType::Directory)
    }

    fn open_handle(&mut self, node_id: usize, offset: usize, flags: OpenFlags) -> FileHandle {
        if let Some(node) = self.nodes.get_mut(&node_id) {
            node.open_count += 1;
        }
        let handle = self.next_handle.fetch_add(1, Ordering::SeqCst);
        self.open_handles.insert(handle, OpenMemHandle { node_id, offset, flags });
        handle
    }

    fn handle(&self, id: FileHandle) -> Result<&OpenMemHandle> {
        self.open_handles.get(&id).ok_or(VfsError::InvalidDescriptor)
    }

    fn capability_path(&self, handle: FileHandle) -> Result<String> {
        let h = self.handle(handle)?;
        if let Some(i) = usize::MAX.checked_sub(h.node_id).filter(|i| *i < self.base_dirs.len()) {
            return Ok(String::from(self.base_dirs[i]));
        }
        self.nodes.get(&h.node_id).and_then(|node| node.path.as_deref())
            .map(String::from).ok_or(VfsError::NotFound)
    }

    fn is_direct_child(parent: &str, child: &str) -> bool {
        let parent = Self::clean(parent);
        let child = Self::clean(child);

        if parent.is_empty() {
            !child.is_empty() && !child.contains('/')
        } else {
            child.starts_with(parent)
                && child.len() > parent.len()
                && child.as_bytes()[parent.len()] == b'/'
                && !child[parent.len() + 1..].contains('/')
        }
    }
    // Select EOF from the live node without changing the open handle's
    // offset. Only a successful backend write commits its next cursor.
    fn write_handle(&mut self, handle: FileHandle, buf: &[u8], force_append: bool) -> Result<usize> {
        let handle = self.open_handles.get_mut(&handle)
            .ok_or(VfsError::InvalidDescriptor)?;
        if !handle.flags.can_write() {
            return Err(VfsError::PermissionDenied);
        }

        let node = self.nodes.get_mut(&handle.node_id)
            .ok_or(VfsError::InvalidDescriptor)?;

        if node.file_type != FileType::File {
            return Err(VfsError::IsADirectory);
        }

        let offset = if force_append || handle.flags.append() {
            node.data.len()
        } else {
            handle.offset
        };
        let end = offset.checked_add(buf.len()).ok_or(VfsError::FileTooBig)?;
        // Cap a single RAM file so a runaway writer cannot grow it until the
        // kernel heap is exhausted (an unbounded write used to OOM-abort the
        // whole kernel). Honest error (EFBIG) instead of taking the system down.
        if end > MAX_MEMFS_FILE_SIZE {
            return Err(VfsError::FileTooBig);
        }
        if end > node.data.len() {
            node.data.resize(end)?;
        }
        node.data.write_at(offset, buf)?;
        node.version = node.version.wrapping_add(1);
        handle.offset = end;
        Ok(buf.len())
    }

}

impl FileSystem for MemFs {
    fn cap_relation(&mut self,source:FileHandle,destination:FileHandle)->Result<dunit_file_cap_abi::Relation>{
        let source=self.capability_path(source)?;let destination=self.capability_path(destination)?;
        Ok(dunit_file_cap_abi::Relation::paths(&source,&destination))
    }
    fn cap_open(&mut self, path: &str, flags: OpenFlags) -> Result<FileHandle> {
        if flags.can_write() || flags.create() || flags.trunc() {
            self.check_boot_mutation(path)?;
        }
        let clean = Self::clean(path);
        // The virtual root spans mount points, not one backend inode.
        if clean.is_empty() { return Err(VfsError::Unsupported); }
        let node_id = if let Some(i) = self.base_dirs.iter().position(|p| *p == clean) {
            usize::MAX - i
        } else {
            self.node_id(clean).ok_or(VfsError::NotFound)?
        };
        Ok(self.open_handle(node_id, 0, flags))
    }
    fn cap_child(&mut self, parent: FileHandle, path: &str, flags: OpenFlags) -> Result<FileHandle> {
        if !super::types::relative(path) { return Err(VfsError::InvalidPath); }
        let base = self.capability_path(parent)?;
        if self.stat_handle(parent)?.file_type != FileType::Directory { return Err(VfsError::NotADirectory); }
        let mut child=base; child.push('/'); child.push_str(path);
        self.cap_open(&child, flags)
    }
    fn cap_readdir(&mut self, handle: FileHandle) -> Result<Vec<DirEntry>> {
        let path = self.capability_path(handle)?;
        if self.stat_handle(handle)?.file_type != FileType::Directory { return Err(VfsError::NotADirectory); }
        if self.linked_nodes().any(|(name, _)| {
            Self::is_direct_child(&path, name) && Self::basename(name).len() > 64
        }) {
            return Err(VfsError::FileTooBig);
        }
        self.readdir(&path)
    }
    fn cap_remove(&mut self, handle: FileHandle) -> Result<()> {
        if !self.handle(handle)?.flags.can_write() { return Err(VfsError::PermissionDenied); }
        let path = self.capability_path(handle)?;
        match self.stat_handle(handle)?.file_type {
            FileType::File => self.remove(&path),
            FileType::Directory => self.remove_dir(&path),
            FileType::Device => Err(VfsError::Unsupported),
        }
    }
    fn cap_move_to(&mut self, source: FileHandle, destination: FileHandle, leaf: &str) -> Result<()> {
        if !super::types::relative(leaf) || leaf.contains('/') { return Err(VfsError::InvalidPath); }
        for h in [source,destination] {
            if !self.handle(h)?.flags.can_write() { return Err(VfsError::PermissionDenied); }
        }
        let old=self.capability_path(source)?;
        let mut new=self.capability_path(destination)?;
        if self.stat_handle(destination)?.file_type != FileType::Directory { return Err(VfsError::NotADirectory); }
        new.push('/');new.push_str(leaf);
        self.rename(&old,&new)
    }
    fn cap_create_child(&mut self,parent:FileHandle,leaf:&str,kind:FileType,flags:OpenFlags)->Result<FileHandle> {
        if !super::types::relative(leaf)||leaf.contains('/'){return Err(VfsError::InvalidPath);}
        if !self.handle(parent)?.flags.can_write(){return Err(VfsError::PermissionDenied);}
        if self.stat_handle(parent)?.file_type!=FileType::Directory{return Err(VfsError::NotADirectory);}
        let mut path=self.capability_path(parent)?;path.push('/');path.push_str(leaf);
        match kind {FileType::File=>self.create(&path)?,FileType::Directory=>self.mkdir(&path)?,FileType::Device=>return Err(VfsError::Unsupported)}
        self.cap_open(&path,flags)
    }
    fn open(&mut self, path: &str, flags: OpenFlags) -> Result<FileHandle> {
        if !flags.is_valid() {
            return Err(VfsError::InvalidPath);
        }

        if flags.can_write() || flags.create() || flags.trunc() {
            self.check_boot_mutation(path)?;
        }
        let clean = Self::clean(path);
        let id = self.node_id(clean);
        let virtual_dir = clean.is_empty() || self.is_base_dir(clean);
        // O_EXCL: exclusive create must fail if the path already exists.
        if flags.create() && flags.is_exclusive() && (virtual_dir || id.is_some()) {
            return Err(VfsError::AlreadyExists);
        }
        if virtual_dir {
            return Err(VfsError::IsADirectory);
        }

        let id = match id {
            Some(id) => id,
            None if flags.create() => self.create_node(clean, FileType::File)?,
            None => return Err(VfsError::NotFound),
        };
        let node = self.nodes.get_mut(&id).unwrap();
        match node.file_type {
            FileType::Directory => Err(VfsError::IsADirectory),
            FileType::File => {
                if flags.trunc() {
                    if !flags.can_write() {
                        return Err(VfsError::PermissionDenied);
                    }
                    node.data.clear()?;
                    node.version = node.version.wrapping_add(1);
                }

                let offset = if flags.append() { node.data.len() } else { 0 };
                Ok(self.open_handle(id, offset, flags))
            }
            FileType::Device => Err(VfsError::Unsupported),
        }
    }

    fn read(&mut self, handle: FileHandle, buf: &mut [u8]) -> Result<usize> {
        let handle = self.open_handles.get_mut(&handle)
            .ok_or(VfsError::InvalidDescriptor)?;
        if !handle.flags.can_read() {
            return Err(VfsError::PermissionDenied);
        }

        let offset = handle.offset;
        let node = self.nodes.get(&handle.node_id)
            .ok_or(VfsError::InvalidDescriptor)?;

        if node.file_type != FileType::File {
            return Err(VfsError::IsADirectory);
        }

        let data = node.data.as_slice();
        let bytes_read = if offset >= data.len() {
            0
        } else {
            let len = buf.len().min(data.len() - offset);
            buf[..len].copy_from_slice(&data[offset..offset + len]);
            len
        };

        handle.offset += bytes_read;
        Ok(bytes_read)
    }

    fn write(&mut self, handle: FileHandle, buf: &[u8]) -> Result<usize> {
        self.write_handle(handle, buf, false)
    }

    fn append_write(&mut self, handle: FileHandle, buf: &[u8]) -> Result<usize> {
        self.write_handle(handle, buf, true)
    }

    fn close(&mut self, handle: FileHandle) -> Result<()> {
        let handle = self.open_handles.remove(&handle)
            .ok_or(VfsError::InvalidDescriptor)?;
        if let Some(node) = self.nodes.get_mut(&handle.node_id) {
            node.open_count -= 1;
            if node.open_count == 0 && node.path.is_none() {
                self.nodes.remove(&handle.node_id);
            }
        }
        Ok(())
    }

    fn seek(&mut self, handle: FileHandle, offset: i64, whence: u32) -> Result<u64> {
        let handle = self.open_handles.get_mut(&handle)
            .ok_or(VfsError::InvalidDescriptor)?;
        let node = self.nodes.get(&handle.node_id)
            .ok_or(VfsError::InvalidDescriptor)?;
        if node.file_type != FileType::File {
            return Err(VfsError::IsADirectory);
        }
        let size = node.data.len() as i64;
        let base = match whence {
            0 => 0,                                       // SEEK_SET
            1 => handle.offset as i64,                   // SEEK_CUR
            2 => size,                                    // SEEK_END
            _ => return Err(VfsError::InvalidPath),
        };
        let new = base.checked_add(offset).ok_or(VfsError::InvalidPath)?;
        if new < 0 {
            return Err(VfsError::InvalidPath);
        }
        handle.offset = new as usize;
        Ok(new as u64)
    }

    fn stat_handle(&mut self, handle: FileHandle) -> Result<FileStat> {
        let node_id = self.handle(handle)?.node_id;
        if usize::MAX.checked_sub(node_id).is_some_and(|i| i < self.base_dirs.len()) {
            return Ok(FileStat { file_type: FileType::Directory, size: 0 });
        }
        let node = self.nodes.get(&node_id)
            .ok_or(VfsError::InvalidDescriptor)?;
        Ok(FileStat {
            file_type: node.file_type,
            size: node.data.len(),
        })
    }

    fn ftruncate_handle(&mut self, handle: FileHandle, len: u64) -> Result<()> {
        let handle = self.handle(handle)?;
        if !handle.flags.can_write() {
            return Err(VfsError::PermissionDenied);
        }
        let node_id = handle.node_id;
        let node = self.nodes.get_mut(&node_id)
            .ok_or(VfsError::InvalidDescriptor)?;
        if node.file_type != FileType::File {
            return Err(VfsError::IsADirectory);
        }
        let len = usize::try_from(len).map_err(|_| VfsError::FileTooBig)?;
        if len > MAX_MEMFS_FILE_SIZE {
            return Err(VfsError::FileTooBig);
        }
        // ftruncate changes only the size (grow with zeros / shrink); the
        // handle's offset is intentionally left where it is (POSIX).
        node.data.resize(len)?;
        node.version = node.version.wrapping_add(1);
        Ok(())
    }

    fn cache_identity(&mut self, handle: FileHandle) -> Option<u64> {
        let node_id = self.open_handles.get(&handle)?.node_id;
        let node = self.nodes.get(&node_id)?;
        if node.file_type != FileType::File {
            return None;
        }
        Some(((node_id as u64) & 0xFFFF_FFFF) | (node.version << 32))
    }

    fn readdir(&mut self, path: &str) -> Result<Vec<DirEntry>> {
        let clean = Self::clean(path);
        let mut entries = Vec::new();

        if clean.is_empty() {
            for base_dir in self.base_dirs.iter() {
                entries.push(DirEntry::new(base_dir, FileType::Directory));
            }
            for (name, node) in self.linked_nodes() {
                if Self::is_direct_child("", name) && !self.is_base_dir(name) {
                    entries.push(DirEntry::new(Self::basename(name), node.file_type));
                }
            }
            return Ok(entries);
        }

        let kind = self.node_type(clean).ok_or(VfsError::NotFound)?;
        if kind != FileType::Directory {
            return Err(VfsError::NotADirectory);
        }

        for (name, node) in self.linked_nodes() {
            if Self::is_direct_child(clean, name) {
                entries.push(DirEntry::new(Self::basename(name), node.file_type));
            }
        }

        Ok(entries)
    }

    fn readdir_into(&mut self, path: &str, entries: &mut [DirEntry]) -> Result<usize> {
        let mut count = 0;
        let clean = Self::clean(path);

        if clean.is_empty() {
            for base_dir in self.base_dirs.iter() {
                if count < entries.len() {
                    entries[count] = DirEntry::new(base_dir, FileType::Directory);
                    count += 1;
                }
            }

            for (name, node) in self.linked_nodes() {
                if Self::is_direct_child("", name) && !self.is_base_dir(name) {
                    if count < entries.len() {
                        entries[count] = DirEntry::new(Self::basename(name), node.file_type);
                        count += 1;
                    }
                }
            }
            return Ok(count);
        }

        let kind = self.node_type(clean).ok_or(VfsError::NotFound)?;
        if kind != FileType::Directory {
            return Err(VfsError::NotADirectory);
        }

        for (name, node) in self.linked_nodes() {
            if Self::is_direct_child(clean, name) {
                if count < entries.len() {
                    entries[count] = DirEntry::new(Self::basename(name), node.file_type);
                    count += 1;
                }
            }
        }

        Ok(count)
    }

    fn create(&mut self, path: &str) -> Result<()> {
        self.create_node(path, FileType::File).map(|_| ())
    }

    fn mkdir(&mut self, path: &str) -> Result<()> {
        self.create_node(path, FileType::Directory).map(|_| ())
    }

    fn remove(&mut self, path: &str) -> Result<()> {
        self.check_boot_mutation(path)?;
        let clean = Self::clean(path);
        if clean.is_empty() {
            return Err(VfsError::InvalidPath);
        }
        let id = self.node_id(clean).ok_or(VfsError::NotFound)?;
        let node = &self.nodes[&id];
        // Only Owned nodes are mutable; asset/static entries are read-only.
        if matches!(node.data, MemData::Static(_)) {
            return Err(VfsError::PermissionDenied);
        }
        if node.file_type != FileType::File {
            return Err(VfsError::IsADirectory);
        }
        self.unlink_node(id, clean);
        Ok(())
    }

    fn remove_dir(&mut self, path: &str) -> Result<()> {
        self.check_boot_directory_move(path)?;
        let clean = Self::clean(path);
        if clean.is_empty() {
            return Err(VfsError::InvalidPath);
        }
        let id = self.node_id(clean).ok_or(VfsError::NotFound)?;
        let node = &self.nodes[&id];
        if matches!(node.data, MemData::Static(_)) {
            return Err(VfsError::PermissionDenied);
        }
        if node.file_type != FileType::Directory {
            return Err(VfsError::NotADirectory);
        }
        // Reject non-empty directories (any node living beneath this path).
        let mut prefix = String::from(clean);
        prefix.push('/');
        if self
            .linked_nodes()
            .any(|(name, _)| name.starts_with(prefix.as_str()))
        {
            return Err(VfsError::DirectoryNotEmpty);
        }
        self.unlink_node(id, clean);
        Ok(())
    }

    fn rename(&mut self, old: &str, new: &str) -> Result<()> {
        self.check_boot_directory_move(old)?;
        self.check_boot_directory_move(new)?;
        let old_clean = Self::clean(old);
        let new_clean = Self::clean(new);
        if old_clean.is_empty() || new_clean.is_empty() {
            return Err(VfsError::InvalidPath);
        }
        if old_clean == new_clean {
            return Ok(());
        }
        // A directory cannot be moved inside its own subtree.
        let mut old_slash = String::from(old_clean);
        old_slash.push('/');
        if new_clean.starts_with(&old_slash) {
            return Err(VfsError::InvalidPath);
        }

        let id = self.node_id(old_clean).ok_or(VfsError::NotFound)?;
        // Only Owned nodes are mutable; asset/static entries are read-only.
        if matches!(self.nodes[&id].data, MemData::Static(_)) {
            return Err(VfsError::PermissionDenied);
        }
        if self.node_type(new_clean).is_some() {
            return Err(VfsError::AlreadyExists);
        }
        if !self.parent_exists(new_clean) {
            return Err(VfsError::NotFound);
        }

        let node = self.nodes.get_mut(&id).unwrap();
        let is_dir = node.file_type == FileType::Directory;
        Self::move_path(&mut self.paths, id, node, Arc::from(new_clean));

        if is_dir {
            // Re-home every descendant: "<old>/<rest>" -> "<new>/<rest>".
            for (&id, node) in &mut self.nodes {
                let Some(path) = node.path.as_deref().filter(|path| path.starts_with(&old_slash)) else {
                    continue;
                };
                let mut moved = String::from(new_clean);
                moved.push_str(&path[old_clean.len()..]);
                Self::move_path(&mut self.paths, id, node, Arc::from(moved));
            }
        }
        // Open descriptors refer to stable node identities, so renaming a name
        // never invalidates or retargets an existing open description.
        Ok(())
    }

    fn truncate(&mut self, path: &str) -> Result<()> {
        self.check_boot_mutation(path)?;
        let clean = Self::clean(path);
        if clean.is_empty() {
            return Err(VfsError::InvalidPath);
        }
        let id = self.node_id(clean).ok_or(VfsError::NotFound)?;
        let node = self.nodes.get_mut(&id).unwrap();
        if node.file_type != FileType::File {
            return Err(VfsError::IsADirectory);
        }
        node.data.clear()?;
        node.version = node.version.wrapping_add(1);
        Ok(())
    }

    fn path_access(&mut self, path: &str, mode: PathAccess) -> Result<()> {
        let kind = self.node_type(path).ok_or(VfsError::NotFound)?;
        if mode.existence_only() { return Ok(()); }
        // Directory SEARCH corresponds to native name traversal, not ELF
        // execution. We do not infer file executable status from its type.
        match kind {
            FileType::Device => return Err(VfsError::Unsupported),
            FileType::File if mode.search() => return Err(VfsError::Unsupported),
            _ => {}
        }
        if mode.write() {
            self.check_boot_mutation(path)?;
            if self.node_id(path).is_some_and(|id| matches!(self.nodes[&id].data, MemData::Static(_))) {
                return Err(VfsError::PermissionDenied);
            }
        }
        // All regular MemFS files are readable, and all directories are
        // listable/traversable in the admitted native namespace. For writes
        // this only reports policy, never disk/memory space or a reservation.
        Ok(())
    }

    fn stat(&mut self, path: &str) -> Result<FileStat> {
        let clean = Self::clean(path);
        if clean.is_empty() || self.is_base_dir(clean) {
            return Ok(FileStat {
                file_type: FileType::Directory,
                size: 0,
            });
        }

        let id = self.node_id(clean).ok_or(VfsError::NotFound)?;
        let node = &self.nodes[&id];
        Ok(FileStat {
            file_type: node.file_type,
            size: node.data.len(),
        })
    }
}

impl Default for MemFs {
    fn default() -> Self {
        Self::new()
    }
}
