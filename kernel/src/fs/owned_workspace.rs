// Isolated, private volatile workspace policy over the actual MemFS backend.
// The backend cannot escape: no ambient VFS mount, FileSystem implementation,
// raw file handles, or global filesystem metadata. All scoped operations take
// the kernel-issued opaque principal and one exclusive workspace borrow.
//
// The native private workspace service admits through the registered ordinary
// process lineage slot, not the ambient VFS. Do not mount this behind legacy
// paths or advertise POSIX owner/mode, chmod or Git support until actor-aware
// VFS/descriptor routing is verified.
use super::{DirEntry, FileHandle, FileStat, FileSystem, FileType, MemFs, OpenFlags, Result, VfsError};
use crate::{process::NativePrincipal, sync::SpinLock};
use alloc::{string::String, sync::Arc, vec::Vec};

const R: u16 = 4;
const W: u16 = 2;
const X: u16 = 1;
const ROOT_MODE: u16 = 0o700;
const MAX_NODES: usize = 128;
const MAX_BYTES: u64 = 4 * 1024 * 1024;
const MAX_OPEN_LEASES: usize = 256;
pub(crate) const DIRECTORY_RECORD_BYTES: usize = 80;
pub(crate) const DIRECTORY_MAX_RECORDS: usize = MAX_NODES;

/// Native two-class mode: owner/public, with no group service. The ordinary
/// 9-bit representation is accepted only when group bits equal public bits.
/// Never silently advertise or ignore distinct group, setid or sticky bits.
/// Regular executable mode is outside this data-only workspace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Mode(u16);
impl Mode {
    fn new(bits: u16, kind: FileType) -> Result<Self> {
        if bits & !0o777 != 0 { return Err(VfsError::InvalidInput); }
        if ((bits >> 3) & 7) != (bits & 7) { return Err(VfsError::Unsupported); }
        match kind {
            FileType::File if bits & 0o111 != 0 => Err(VfsError::Unsupported),
            FileType::File | FileType::Directory => Ok(Self(bits)),
            FileType::Device => Err(VfsError::Unsupported),
        }
    }

    fn permits(self, owner: NativePrincipal, actor: NativePrincipal, mask: u16) -> Result<()> {
        if mask & !7 != 0 { return Err(VfsError::InvalidInput); }
        let bits = if owner == actor { (self.0 >> 6) & 7 } else { self.0 & 7 };
        if bits & mask == mask { Ok(()) } else { Err(VfsError::PermissionDenied) }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Metadata {
    owner: NativePrincipal,
    mode: Mode,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct OwnedStat {
    /// Actual MemFS node ID; root is an explicitly reserved virtual node.
    inode: usize,
    metadata: Metadata,
    stat: FileStat,
}

/// One immutable slot per registered process lineage. This opaque wrapper
/// deliberately exposes no lock, namespace, raw handle or slot ID.
#[derive(Clone)]
pub(crate) struct WorkspaceSlot(Arc<WorkspaceSlotInner>);

struct WorkspaceSlotInner {
    owner: NativePrincipal,
    store: SpinLock<Option<OwnedWorkspace>>,
}

impl WorkspaceSlot {
    pub(crate) fn new(owner: NativePrincipal) -> Result<Self> {
        Arc::try_new(WorkspaceSlotInner { owner, store: SpinLock::new(None) })
            .map(Self).map_err(|_| VfsError::OutOfMemory)
    }

    pub(crate) fn admit(&self, actor: NativePrincipal) -> Result<()> {
        if actor != self.0.owner { return Err(VfsError::PermissionDenied); }
        let mut slot = self.0.store.lock();
        if slot.is_some() { return Err(VfsError::AlreadyExists); }
        *slot = Some(OwnedWorkspace::admit(actor));
        Ok(())
    }

    pub(crate) fn with<T>(&self, actor: NativePrincipal,
        operation: impl FnOnce(&mut OwnedWorkspace) -> Result<T>) -> Result<T> {
        if actor != self.0.owner { return Err(VfsError::PermissionDenied); }
        let mut slot = self.0.store.lock();
        let workspace = slot.as_mut().ok_or(VfsError::PermissionDenied)?;
        workspace.admitted(actor)?;
        operation(workspace)
    }
}

/// A private, shared inode lease over an actual MemFS open description.
/// The backend handle never escapes this module. The exact workspace and
/// original access mask bind the grant; live inode mode governs every I/O.
/// Directory traversal is checked at open, not repeated through a stale name.
pub(crate) struct WorkspaceDescription {
    slot: WorkspaceSlot,
    lease: Option<(usize, FileHandle)>,
    mask: u16,
}

impl core::fmt::Debug for WorkspaceDescription {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("WorkspaceDescription").finish_non_exhaustive()
    }
}

impl WorkspaceSlot {
    /// Prepare the Arc before mutating data or inserting a new file.
    pub(crate) fn open(&self, actor: NativePrincipal, path: String, raw: u32, mode: u16) -> Result<Arc<WorkspaceDescription>> {
        let flags = OpenFlags::from_bits(raw);
        if !flags.is_valid() || (!flags.create() && mode != 0) { return Err(VfsError::InvalidInput); }
        let mask = (if flags.can_read() { R } else { 0 }) | (if flags.can_write() { W } else { 0 });
        let new_mode = if flags.create() { Some(Mode::new(mode, FileType::File)?) } else { None };
        let mut description = Arc::try_new(WorkspaceDescription {
            slot: self.clone(), lease: None, mask,
        }).map_err(|_| VfsError::OutOfMemory)?;
        let prepared = Arc::get_mut(&mut description).expect("unpublished description");
        let lease = self.with(actor, |ws| {
            if ws.fs.open_handles.len() >= MAX_OPEN_LEASES { return Err(VfsError::NoSpace); }
            let object = match ws.resolve(actor, &path) {
                Ok(object) => {
                    if flags.is_exclusive() { return Err(VfsError::AlreadyExists); }
                    if object.stat.file_type != FileType::File { return Err(VfsError::IsADirectory); }
                    OwnedWorkspace::permits(object, actor, mask)?;
                    object
                }
                Err(VfsError::NotFound) if flags.create() => {
                    new_mode.expect("create mode").permits(actor, actor, mask)?;
                    ws.create(actor, &path, FileType::File, mode)?;
                    ws.resolve(actor, &path)?
                }
                Err(error) => return Err(error),
            };
            // Only the policy creates files and attaches metadata. The
            // actual backend open retains a stable inode and its own cursor.
            let real_flags = OpenFlags::from_bits(raw & !(OpenFlags::CREATE.bits() | OpenFlags::EXCL.bits()));
            let handle = ws.fs.open(&path, real_flags)?;
            Ok((object.inode, handle))
        })?;
        prepared.lease = Some(lease);
        Ok(description)
    }
}

impl WorkspaceDescription {
    fn with<T>(&self, actor: NativePrincipal, slot: &WorkspaceSlot, mask: u16,
        operation: impl FnOnce(&mut OwnedWorkspace, FileHandle, OwnedStat) -> Result<T>) -> Result<T> {
        if !Arc::ptr_eq(&self.slot.0, &slot.0) { return Err(VfsError::PermissionDenied); }
        if self.mask & mask != mask { return Err(VfsError::PermissionDenied); }
        let (inode, handle) = self.lease.ok_or(VfsError::InvalidDescriptor)?;
        self.slot.with(actor, |ws| {
            if ws.fs.handle(handle)?.node_id != inode { return Err(VfsError::InvalidDescriptor); }
            let stat = ws.fs.stat_handle(handle)?;
            if stat.file_type != FileType::File { return Err(VfsError::InvalidDescriptor); }
            let metadata = ws.metadata[ws.metadata_index(inode)?].1;
            let object = OwnedStat { inode, metadata, stat };
            OwnedWorkspace::permits(object, actor, mask)?;
            operation(ws, handle, object)
        })
    }

    pub(crate) fn read(&self, actor: NativePrincipal, slot: &WorkspaceSlot, bytes: &mut [u8]) -> Result<usize> {
        self.with(actor, slot, R, |ws, handle, _| ws.fs.read(handle, bytes))
    }

    /// Positioned read on the exact leased inode. The backend handle's
    /// shared cursor is never changed, even on EOF, denial or copy failure.
    pub(crate) fn read_fd_at(&self, actor: NativePrincipal, slot: &WorkspaceSlot, offset: u64, bytes: &mut [u8]) -> Result<usize> {
        if offset > i64::MAX as u64 { return Err(VfsError::InvalidInput); }
        let offset = usize::try_from(offset).map_err(|_| VfsError::InvalidInput)?;
        self.with(actor, slot, R, |ws, _, object| {
            let node = ws.fs.nodes.get(&object.inode).ok_or(VfsError::InvalidDescriptor)?;
            let data = node.data.as_slice();
            if offset >= data.len() { return Ok(0); }
            let count = bytes.len().min(data.len() - offset);
            bytes[..count].copy_from_slice(&data[offset..offset+count]);
            Ok(count)
        })
    }

    pub(crate) fn write(&self, actor: NativePrincipal, slot: &WorkspaceSlot, bytes: &[u8]) -> Result<usize> {
        self.with(actor, slot, W, |ws, handle, object| {
            if bytes.is_empty() { return Ok(0); }
            let h = ws.fs.handle(handle)?;
            let start = if h.flags.append() { object.stat.size as u64 } else { h.offset as u64 };
            ws.quota_for_write(start, object.stat.size as u64, bytes.len())?;
            ws.fs.write(handle, bytes)
        })
    }

    pub(crate) fn seek(&self, actor: NativePrincipal, slot: &WorkspaceSlot, by: i64, whence: u32) -> Result<u64> {
        self.with(actor, slot, 0, |ws, handle, _| ws.fs.seek(handle, by, whence))
    }

    pub(crate) fn metadata_v1(&self, actor: NativePrincipal, slot: &WorkspaceSlot) -> Result<[u8; 32]> {
        self.with(actor, slot, 0, |_, _, object| OwnedWorkspace::encode_metadata(object))
    }
    /// Owner-only mode change on the actual leased inode, including after
    /// unlink/replacement. No pathname lookup or fabricated metadata.
    pub(crate) fn chmod(&self, actor: NativePrincipal, slot: &WorkspaceSlot, bits: u16) -> Result<()> {
        self.with(actor, slot, 0, |ws, _, object| {
            if object.metadata.owner != actor || object.inode == 0 { return Err(VfsError::PermissionDenied); }
            let mode = Mode::new(bits, object.stat.file_type)?;
            let index = ws.metadata_index(object.inode)?;
            ws.metadata[index].1.mode = mode;
            Ok(())
        })
    }

}

impl Drop for WorkspaceDescription {
    fn drop(&mut self) {
        let Some((inode, handle)) = self.lease.take() else { return; };
        // FD retirement drops this Arc outside the process owner lock.
        // The description itself retains the slot through this final close.
        let result = self.slot.with(self.slot.0.owner, |ws| {
            ws.fs.close(handle)?;
            ws.retire_unlinked(inode);
            Ok(())
        });
        debug_assert!(result.is_ok(), "private inode lease must close exactly once");
    }
}

/// Explicit trusted admission: the opaque token is not accepted from a user
/// string/number. The root is fixed private; this profile has no delegation.
/// Separate workspaces never share data or a backend namespace.
pub(crate) struct OwnedWorkspace {
    owner: NativePrincipal,
    fs: MemFs,
    // Key by actual node identity, not path. Reserve before creation and
    // retire only after the backend has successfully removed that node.
    metadata: Vec<(usize, Metadata)>,
}

impl OwnedWorkspace {
    pub(crate) fn admit(owner: NativePrincipal) -> Self {
        Self { owner, fs: MemFs::without_base_dirs(), metadata: Vec::new() }
    }

    fn validate(path: &str, root_ok: bool) -> Result<()> {
        if path.is_empty() && root_ok { return Ok(()); }
        if !super::super::types::relative(path)
            || path.split('/').any(|part| part.len() > DirEntry::NAME_CAPACITY)
        {
            return Err(VfsError::InvalidPath);
        }
        Ok(())
    }

    fn admitted(&self, actor: NativePrincipal) -> Result<()> {
        if actor == self.owner { Ok(()) } else { Err(VfsError::PermissionDenied) }
    }

    fn metadata_index(&self, inode: usize) -> Result<usize> {
        self.metadata.iter().position(|(id, _)| *id == inode).ok_or(VfsError::IoError)
    }

    /// Backend lookup only after admission and ancestor traversal.
    fn local_stat(&mut self, path: &str) -> Result<OwnedStat> {
        let stat = self.fs.stat(path)?;
        if path.is_empty() {
            if stat.file_type != FileType::Directory { return Err(VfsError::IoError); }
            return Ok(OwnedStat {
                inode: 0,
                metadata: Metadata { owner: self.owner, mode: Mode(ROOT_MODE) },
                stat,
            });
        }
        let inode = self.fs.node_id(path).ok_or(VfsError::IoError)?;
        let metadata = self.metadata[self.metadata_index(inode)?].1;
        Ok(OwnedStat { inode, metadata, stat })
    }

    fn permits(object: OwnedStat, actor: NativePrincipal, mask: u16) -> Result<()> {
        if object.stat.file_type == FileType::File && mask & X != 0 {
            return Err(VfsError::Unsupported);
        }
        object.metadata.mode.permits(object.metadata.owner, actor, mask)
    }

    fn searchable_directory(object: OwnedStat, actor: NativePrincipal) -> Result<()> {
        if object.stat.file_type != FileType::Directory { return Err(VfsError::NotADirectory); }
        Self::permits(object, actor, X)
    }

    /// Explicit non-lexical ancestor walk: no dot components and no denied
    /// directory skipped. A single mutable borrow resolves and operates on
    /// the actual backend, with no check/use split into ambient paths.
    fn resolve(&mut self, actor: NativePrincipal, path: &str) -> Result<OwnedStat> {
        self.admitted(actor)?;
        Self::validate(path, true)?;
        if !path.is_empty() {
            let root = self.local_stat("")?;
            Self::searchable_directory(root, actor)?;
            for (end, _) in path.match_indices('/') {
                let ancestor = self.local_stat(&path[..end])?;
                Self::searchable_directory(ancestor, actor)?;
            }
        }
        self.local_stat(path)
    }

    fn writable_parent(&mut self, actor: NativePrincipal, path: &str) -> Result<()> {
        self.admitted(actor)?;
        Self::validate(path, false)?;
        let parent = self.resolve(actor, MemFs::parent_path(path))?;
        Self::searchable_directory(parent, actor)?;
        Self::permits(parent, actor, W)
    }

    /// Native private stat wire v1: actual inode, owner lineage, bytes,
    /// permission bits and kind. No POSIX identity or global stat mutation.
    pub(crate) fn metadata_v1(&mut self, actor: NativePrincipal, path: &str) -> Result<[u8; 32]> {
        Self::encode_metadata(self.resolve(actor, path)?)
    }

    fn encode_metadata(object: OwnedStat) -> Result<[u8; 32]> {
        let mut bytes = [0; 32];
        bytes[0..8].copy_from_slice(&(object.inode as u64).to_le_bytes());
        bytes[8..16].copy_from_slice(&(object.metadata.owner.wire() as u64).to_le_bytes());
        bytes[16..24].copy_from_slice(&(object.stat.size as u64).to_le_bytes());
        bytes[24..26].copy_from_slice(&object.metadata.mode.0.to_le_bytes());
        let kind: u16 = match object.stat.file_type { FileType::File => 1, FileType::Directory => 2, _ => return Err(VfsError::Unsupported) };
        bytes[26..28].copy_from_slice(&kind.to_le_bytes());
        Ok(bytes)
    }

    #[cfg(test)]
    fn stat(&mut self, actor: NativePrincipal, path: &str) -> Result<OwnedStat> {
        self.resolve(actor, path)
    }

    pub(crate) fn access(&mut self, actor: NativePrincipal, path: &str, mask: u16) -> Result<()> {
        if mask & !7 != 0 { return Err(VfsError::InvalidInput); }
        let object = self.resolve(actor, path)?;
        Self::permits(object, actor, mask)
    }

    pub(crate) fn create(&mut self, actor: NativePrincipal, path: &str, kind: FileType, mode: u16) -> Result<()> {
        self.writable_parent(actor, path)?;
        let mode = Mode::new(mode, kind)?;
        if self.metadata.len() == MAX_NODES { return Err(VfsError::NoSpace); }
        self.metadata.try_reserve(1).map_err(|_| VfsError::OutOfMemory)?;
        match kind {
            FileType::File => self.fs.create(path)?,
            FileType::Directory => self.fs.mkdir(path)?,
            FileType::Device => return Err(VfsError::Unsupported),
        }
        // Only this module owns the backend, creation must produce a new
        // actual node. A missing ID is a backend invariant failure.
        let inode = self.fs.node_id(path).ok_or(VfsError::IoError)?;
        self.metadata.push((inode, Metadata { owner: actor, mode }));
        Ok(())
    }

    pub(crate) fn chmod(&mut self, actor: NativePrincipal, path: &str, mode: u16) -> Result<()> {
        let object = self.resolve(actor, path)?;
        if object.inode == 0 || object.metadata.owner != actor { return Err(VfsError::PermissionDenied); }
        let mode = Mode::new(mode, object.stat.file_type)?;
        let index = self.metadata_index(object.inode)?;
        self.metadata[index].1.mode = mode;
        Ok(())
    }

    /// One complete immutable directory snapshot, with real child inode
    /// identity and exact UTF-8 bytes. Caller capacity is an entry count.
    /// No state is committed and no partial snapshot is returned on error.
    pub(crate) fn directory_snapshot(&mut self, actor: NativePrincipal, path: &str, capacity: usize) -> Result<Vec<u8>> {
        if capacity == 0 || capacity > DIRECTORY_MAX_RECORDS { return Err(VfsError::InvalidInput); }
        let object = self.resolve(actor, path)?;
        Self::searchable_directory(object, actor)?;
        Self::permits(object, actor, R)?;
        let count = self.fs.linked_nodes().filter(|(name, _)| MemFs::is_direct_child(path, name)).count();
        if count > capacity { return Err(VfsError::NoSpace); }
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(count * DIRECTORY_RECORD_BYTES).map_err(|_| VfsError::OutOfMemory)?;
        for (name, node) in self.fs.linked_nodes().filter(|(name, _)| MemFs::is_direct_child(path, name)) {
            let inode = self.fs.node_id(name).ok_or(VfsError::IoError)?;
            self.metadata_index(inode)?;
            let name = MemFs::basename(name).as_bytes();
            if name.is_empty() || name.len() > DirEntry::NAME_CAPACITY { return Err(VfsError::IoError); }
            let kind: u16 = match node.file_type {
                FileType::File => 1,
                FileType::Directory => 2,
                _ => return Err(VfsError::Unsupported),
            };
            let mut record = [0; DIRECTORY_RECORD_BYTES];
            record[0..8].copy_from_slice(&(inode as u64).to_le_bytes());
            record[8..10].copy_from_slice(&kind.to_le_bytes());
            record[10..12].copy_from_slice(&(name.len() as u16).to_le_bytes());
            record[16..16 + name.len()].copy_from_slice(name);
            bytes.extend_from_slice(&record);
        }
        Ok(bytes)
    }

    pub(crate) fn remove_directory(&mut self, actor: NativePrincipal, path: &str) -> Result<()> {
        self.remove(actor, path, FileType::Directory)
    }

    #[cfg(test)]
    fn readdir(&mut self, actor: NativePrincipal, path: &str) -> Result<Vec<DirEntry>> {
        let object = self.resolve(actor, path)?;
        Self::searchable_directory(object, actor)?;
        Self::permits(object, actor, R)?;
        self.fs.readdir(path)
    }

    /// Quota includes unlinked but still-open nodes. MemFS's public stats
    /// count linked files only, so the private allocation accounting is exact.
    fn quota_for_write(&self, offset: u64, size: u64, count: usize) -> Result<()> {
        let end = offset.checked_add(count as u64).ok_or(VfsError::FileTooBig)?;
        let growth = end.saturating_sub(size);
        let bytes = self.fs.nodes.values().map(|node| node.data.len() as u64).sum::<u64>();
        if bytes.checked_add(growth).filter(|bytes| *bytes <= MAX_BYTES).is_none() {
            return Err(VfsError::NoSpace);
        }
        Ok(())
    }

    fn retire_unlinked(&mut self, inode: usize) {
        if !self.fs.nodes.contains_key(&inode) {
            if let Some(index) = self.metadata.iter().position(|(id, _)| *id == inode) {
                self.metadata.swap_remove(index);
            }
        }
    }

    /// No description escapes the workspace. Close on both result paths.
    fn io_at(
        &mut self, path: &str, flags: OpenFlags, offset: u64,
        operation: impl FnOnce(&mut MemFs, FileHandle) -> Result<usize>,
    ) -> Result<usize> {
        let offset = i64::try_from(offset).map_err(|_| VfsError::InvalidInput)?;
        let handle = self.fs.open(path, flags)?;
        let result = self.fs.seek(handle, offset, 0).and_then(|_| operation(&mut self.fs, handle));
        let close = self.fs.close(handle);
        result.and_then(|count| close.map(|()| count))
    }

    pub(crate) fn read_at(&mut self, actor: NativePrincipal, path: &str, offset: u64, buf: &mut [u8]) -> Result<usize> {
        let object = self.resolve(actor, path)?;
        if object.stat.file_type != FileType::File { return Err(VfsError::IsADirectory); }
        Self::permits(object, actor, R)?;
        self.io_at(path, OpenFlags::READ, offset, |fs, handle| fs.read(handle, buf))
    }

    pub(crate) fn write_at(&mut self, actor: NativePrincipal, path: &str, offset: u64, buf: &[u8]) -> Result<usize> {
        let object = self.resolve(actor, path)?;
        if object.stat.file_type != FileType::File { return Err(VfsError::IsADirectory); }
        Self::permits(object, actor, W)?;
        if buf.is_empty() { return Ok(0); }
        self.quota_for_write(offset, object.stat.size as u64, buf.len())?;
        self.io_at(path, OpenFlags::WRITE, offset, |fs, handle| fs.write(handle, buf))
    }

    /// Native same-workspace regular file rename with replacement. All
    /// validation precedes mutation, and the workspace lock spans the whole
    /// namespace transaction. For existing destination reuse its Arc path
    /// and map entry, so replacement allocates nothing after mutation starts.
    pub(crate) fn replace_file(&mut self, actor: NativePrincipal, from: &str, to: &str) -> Result<()> {
        self.writable_parent(actor, from)?;
        self.writable_parent(actor, to)?;
        let source = self.resolve(actor, from)?;
        if source.stat.file_type != FileType::File { return Err(VfsError::IsADirectory); }
        if from == to { return Ok(()); }
        let destination = match self.resolve(actor, to) {
            Ok(object) => object,
            Err(VfsError::NotFound) => return self.fs.rename(from, to),
            Err(error) => return Err(error),
        };
        if destination.stat.file_type != FileType::File { return Err(VfsError::IsADirectory); }
        // The backend is private and contains exclusively owned regular
        // files/directories. Never permit this helper on a static or ambient
        // file, even if a future caller widens the backend's construction.
        for inode in [source.inode, destination.inode] {
            let node = self.fs.nodes.get(&inode).ok_or(VfsError::IoError)?;
            if !matches!(node.data, super::MemData::Owned(_)) { return Err(VfsError::PermissionDenied); }
        }
        let target_path = self.fs.nodes[&destination.inode].path.clone().ok_or(VfsError::IoError)?;
        if self.fs.paths.get(from) != Some(&source.inode) || self.fs.paths.get(to) != Some(&destination.inode) {
            return Err(VfsError::IoError);
        }
        // No fallible operation follows this point. Open backend handles
        // retain their node IDs even when the name is atomically reassigned.
        self.fs.paths.remove(from);
        *self.fs.paths.get_mut(to).expect("validated destination") = source.inode;
        self.fs.nodes.get_mut(&source.inode).expect("validated source").path = Some(target_path);
        let old = self.fs.nodes.get_mut(&destination.inode).expect("validated destination");
        old.path = None;
        if old.open_count == 0 { self.fs.nodes.remove(&destination.inode); }
        self.retire_unlinked(destination.inode);
        Ok(())
    }

    /// Atomic no-replace publication for existing regular files. This is
    /// separate from replacement so loose-object callers can distinguish
    /// EEXIST without a check/use race.
    pub(crate) fn publish_file(&mut self, actor: NativePrincipal, from: &str, to: &str) -> Result<()> {
        self.writable_parent(actor, from)?;
        self.writable_parent(actor, to)?;
        let source = self.resolve(actor, from)?;
        if source.stat.file_type != FileType::File { return Err(VfsError::IsADirectory); }
        match self.resolve(actor, to) {
            Ok(_) => Err(VfsError::AlreadyExists),
            Err(VfsError::NotFound) => self.fs.rename(from, to),
            Err(error) => Err(error),
        }
    }

    pub(crate) fn unlink_file(&mut self, actor: NativePrincipal, path: &str) -> Result<()> {
        self.remove(actor, path, FileType::File)
    }

    /// No replacement profile: preserve existing MemFS behavior. Atomic
    /// replacement, open-description lifetime and persistent modes are separate.
    #[cfg(test)]
    fn rename(&mut self, actor: NativePrincipal, from: &str, to: &str) -> Result<()> {
        self.writable_parent(actor, from)?;
        self.writable_parent(actor, to)?;
        let object = self.resolve(actor, from)?;
        if object.stat.file_type == FileType::Directory && to.len() > from.len()
            && self.fs.linked_nodes().any(|(name, _)| {
                name.starts_with(from) && name.as_bytes().get(from.len()) == Some(&b'/')
                    && to.len() + (name.len() - from.len()) > 255
            }) {
            return Err(VfsError::InvalidPath);
        }
        self.fs.rename(from, to)
    }

    fn remove(&mut self, actor: NativePrincipal, path: &str, kind: FileType) -> Result<()> {
        self.writable_parent(actor, path)?;
        let object = self.resolve(actor, path)?;
        self.metadata_index(object.inode)?;
        match kind {
            FileType::File => self.fs.remove(path)?,
            FileType::Directory => self.fs.remove_dir(path)?,
            FileType::Device => return Err(VfsError::Unsupported),
        }
        self.retire_unlinked(object.inode);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lineage::{LaunchOrigin, PrincipalSequence};

    fn identities() -> (NativePrincipal, NativePrincipal, NativePrincipal) {
        let sequence = PrincipalSequence::new();
        let owner = LaunchOrigin::KernelRoot.principal(&sequence).unwrap();
        let inherited = LaunchOrigin::Inherited(owner).principal(&sequence).unwrap();
        let independent = LaunchOrigin::KernelRoot.principal(&sequence).unwrap();
        assert_eq!(owner, inherited);
        assert_ne!(owner, independent);
        (owner, inherited, independent)
    }

    #[test]
    fn positioned_read_preserves_shared_cursor_and_exact_unlinked_inode() {
        let (owner, child, other) = identities();
        let slot = WorkspaceSlot::new(owner).unwrap();
        let foreign = WorkspaceSlot::new(other).unwrap();
        slot.admit(owner).unwrap();
        foreign.admit(other).unwrap();
        let path = || String::from("pack");
        let fd = slot.open(owner, path(), 3|4, 0o600).unwrap();
        fd.write(owner, &slot, b"0123456789").unwrap();
        let duplicate = fd.clone();
        let writeonly = slot.open(owner, path(), 2, 0).unwrap();
        assert_eq!(fd.seek(owner, &slot, 3, 0), Ok(3));
        let mut bytes = [0; 4];
        assert_eq!(duplicate.read_fd_at(child, &slot, 7, &mut bytes), Ok(3));
        assert_eq!(&bytes[..3], b"789");
        assert_eq!(fd.seek(owner, &slot, 0, 1), Ok(3));
        assert_eq!(fd.read_fd_at(owner, &slot, 10, &mut bytes), Ok(0));
        assert_eq!(fd.read_fd_at(owner, &slot, u64::MAX, &mut bytes), Err(VfsError::InvalidInput));
        assert_eq!(writeonly.read_fd_at(owner, &slot, 0, &mut bytes), Err(VfsError::PermissionDenied));
        assert_eq!(fd.read_fd_at(other, &foreign, 0, &mut bytes), Err(VfsError::PermissionDenied));
        slot.with(owner, |ws| ws.unlink_file(owner, "pack")).unwrap();
        let new = slot.open(owner, path(), 3|4, 0o600).unwrap();
        new.write(owner, &slot, b"new").unwrap();
        assert_eq!(fd.read_fd_at(owner, &slot, 0, &mut bytes), Ok(4));
        assert_eq!(&bytes, b"0123");
        assert_eq!(fd.chmod(owner, &slot, 0o200), Ok(()));
        assert_eq!(fd.read_fd_at(owner, &slot, 0, &mut bytes), Err(VfsError::PermissionDenied));
        assert_eq!(fd.chmod(owner, &slot, 0o600), Ok(()));
        assert_eq!(duplicate.read(child, &slot, &mut bytes), Ok(4));
        assert_eq!(&bytes, b"3456");
        assert_eq!(fd.seek(owner, &slot, 0, 1), Ok(7));
    }

    #[test]
    fn directory_snapshot_is_complete_and_real_with_checked_removal() {
        let (owner, _, other) = identities();
        let slot = WorkspaceSlot::new(owner).unwrap();
        slot.admit(owner).unwrap();
        let long = "x".repeat(64);
        slot.with(owner, |ws| {
            ws.create(owner, "list", FileType::Directory, 0o700)?;
            ws.create(owner, "list/alpha", FileType::File, 0o600)?;
            ws.create(owner, "list/sub", FileType::Directory, 0o700)?;
            ws.create(owner, &alloc::format!("list/{long}"), FileType::File, 0o600)?;
            assert_eq!(ws.directory_snapshot(owner, "list", 2), Err(VfsError::NoSpace));
            assert_eq!(ws.directory_snapshot(owner, "list/alpha", 3), Err(VfsError::NotADirectory));
            let snap = ws.directory_snapshot(owner, "list", 3)?;
            assert_eq!(snap.len(), 240);
            for (record, (name, kind)) in snap.chunks_exact(80).zip([("alpha", 1u16), ("sub", 2), (&long, 1)]) {
                let info = ws.metadata_v1(owner, &alloc::format!("list/{name}"))?;
                assert_eq!(&record[..8], &info[..8]);
                assert_eq!(u16::from_le_bytes(record[8..10].try_into().unwrap()), kind);
                assert_eq!(u16::from_le_bytes(record[10..12].try_into().unwrap()) as usize, name.len());
                assert_eq!(&record[12..16], &[0; 4]);
                assert_eq!(&record[16..16+name.len()], name.as_bytes());
                assert!(record[16+name.len()..].iter().all(|b| *b == 0));
            }
            assert_eq!(ws.directory_snapshot(other, "list", 3), Err(VfsError::PermissionDenied));
            assert_eq!(ws.remove_directory(owner, "list"), Err(VfsError::DirectoryNotEmpty));
            assert_eq!(ws.remove_directory(owner, "list/alpha"), Err(VfsError::NotADirectory));
            ws.chmod(owner, "list", 0o500)?;
            assert_eq!(ws.remove_directory(owner, "list/sub"), Err(VfsError::PermissionDenied));
            ws.chmod(owner, "list", 0o300)?;
            assert_eq!(ws.directory_snapshot(owner, "list", 3), Err(VfsError::PermissionDenied));
            ws.chmod(owner, "list", 0o700)?;
            ws.remove_directory(owner, "list/sub")?;
            let fresh = ws.directory_snapshot(owner, "list", 3)?;
            assert_eq!(fresh.len(), 160);
            assert_eq!(snap.len(), 240); // detached original snapshot unchanged
            ws.unlink_file(owner, "list/alpha")?;
            ws.unlink_file(owner, &alloc::format!("list/{long}"))?;
            assert_eq!(ws.directory_snapshot(owner, "list", 3)?, Vec::<u8>::new());
            ws.remove_directory(owner, "list")?;
            assert_eq!(ws.directory_snapshot(owner, "", 3)?, Vec::<u8>::new());
            Ok(())
        }).unwrap();
    }

    #[test]
    fn chmod_by_fd_changes_actual_leased_inode_not_recreated_name() {
        let (owner, child, other) = identities();
        let slot = WorkspaceSlot::new(owner).unwrap();
        let foreign = WorkspaceSlot::new(other).unwrap();
        slot.admit(owner).unwrap();
        foreign.admit(other).unwrap();
        let original = slot.open(owner, String::from("name"), 3|4, 0o600).unwrap();
        original.write(owner, &slot, b"old").unwrap();
        slot.with(owner, |ws| ws.unlink_file(owner, "name")).unwrap();
        let current = slot.open(owner, String::from("name"), 3|4, 0o600).unwrap();
        assert_eq!(original.chmod(other, &foreign, 0o400), Err(VfsError::PermissionDenied));
        assert_eq!(original.chmod(child, &slot, 0o400), Ok(()));
        assert_eq!(original.write(owner, &slot, b"!"), Err(VfsError::PermissionDenied));
        assert_eq!(current.write(owner, &slot, b"new"), Ok(3));
        assert_eq!(u16::from_le_bytes(original.metadata_v1(owner, &slot).unwrap()[24..26].try_into().unwrap()), 0o400);
        assert_eq!(u16::from_le_bytes(current.metadata_v1(owner, &slot).unwrap()[24..26].try_into().unwrap()), 0o600);
        assert_eq!(original.chmod(owner, &slot, 0o755), Err(VfsError::Unsupported));
        assert_eq!(original.chmod(owner, &slot, 0o600), Ok(()));
        assert_eq!(original.write(owner, &slot, b"!"), Ok(1));
        assert_eq!(original.seek(owner, &slot, 0, 0), Ok(0));
        let mut bytes = [0; 4];
        assert_eq!(original.read(owner, &slot, &mut bytes), Ok(4));
        assert_eq!(&bytes, b"old!");
    }

    #[test]
    fn inode_leases_preserve_source_destination_and_unlinked_quota() {
        let (owner, child, other) = identities();
        let slot = WorkspaceSlot::new(owner).unwrap();
        slot.admit(owner).unwrap();
        let source = slot.open(owner, String::from("src"), 3 | 4 | 32, 0o600).unwrap();
        let dest = slot.open(owner, String::from("dst"), 3 | 4 | 32, 0o600).unwrap();
        source.write(owner, &slot, b"source").unwrap();
        dest.write(owner, &slot, b"old").unwrap();
        let src_info = source.metadata_v1(owner, &slot).unwrap();
        let dst_info = dest.metadata_v1(owner, &slot).unwrap();
        assert_ne!(&src_info[..8], &dst_info[..8]);
        assert_eq!(source.seek(owner, &slot, 2, 0), Ok(2));
        assert_eq!(dest.seek(owner, &slot, 1, 0), Ok(1));
        slot.with(owner, |ws| ws.create(owner, "blocked", FileType::Directory, 0o500)).unwrap();
        assert_eq!(slot.with(owner, |ws| ws.replace_file(owner, "src", "blocked/new")), Err(VfsError::PermissionDenied));
        assert_eq!(slot.with(other, |ws| ws.replace_file(other, "src", "dst")), Err(VfsError::PermissionDenied));
        assert_eq!(slot.with(owner, |ws| ws.replace_file(owner, "src", "blocked")), Err(VfsError::IsADirectory));
        assert_eq!(slot.with(owner, |ws| ws.metadata_v1(owner, "src")), Ok(src_info));
        assert_eq!(slot.with(owner, |ws| ws.metadata_v1(owner, "dst")), Ok(dst_info));
        assert_eq!(slot.with(owner, |ws| ws.publish_file(owner, "src", "src")), Err(VfsError::AlreadyExists));
        assert_eq!(slot.with(owner, |ws| ws.publish_file(owner, "src", "dst")), Err(VfsError::AlreadyExists));
        slot.with(owner, |ws| ws.replace_file(owner, "src", "src")).unwrap();
        slot.with(owner, |ws| ws.replace_file(owner, "src", "dst")).unwrap();
        assert_eq!(slot.with(owner, |ws| ws.metadata_v1(owner, "src")), Err(VfsError::NotFound));
        assert_eq!(slot.with(owner, |ws| ws.metadata_v1(owner, "dst")), Ok(src_info));
        assert_eq!(dest.metadata_v1(child, &slot), Ok(dst_info));
        let mut bytes = [0; 8];
        assert_eq!(source.read(owner, &slot, &mut bytes), Ok(4));
        assert_eq!(&bytes[..4], b"urce");
        assert_eq!(dest.read(owner, &slot, &mut bytes), Ok(2));
        assert_eq!(&bytes[..2], b"ld");
        slot.with(owner, |ws| ws.chmod(owner, "dst", 0o400)).unwrap();
        assert_eq!(source.write(owner, &slot, b"x"), Err(VfsError::PermissionDenied));
        assert_eq!(dest.write(owner, &slot, b"!"), Ok(1));
        slot.with(owner, |ws| ws.chmod(owner, "dst", 0o600)).unwrap();
        slot.with(owner, |ws| ws.publish_file(owner, "dst", "moved")).unwrap();
        slot.with(owner, |ws| ws.unlink_file(owner, "moved")).unwrap();
        assert_eq!(slot.with(owner, |ws| ws.metadata_v1(owner, "moved")), Err(VfsError::NotFound));
        let recreated = slot.open(owner, String::from("moved"), 3 | 4 | 32, 0o600).unwrap();
        assert_ne!(&recreated.metadata_v1(owner, &slot).unwrap()[..8], &src_info[..8]);
        assert_eq!(source.seek(owner, &slot, 0, 0), Ok(0));
        assert_eq!(source.read(owner, &slot, &mut bytes), Ok(6));
        assert_eq!(&bytes[..6], b"source");
        // Grow the unlinked source while the old destination is still leased.
        assert_eq!(source.seek(owner, &slot, (MAX_BYTES - 5) as i64, 0), Ok(MAX_BYTES - 5));
        assert_eq!(source.write(owner, &slot, b"x"), Ok(1));
        assert_eq!(recreated.write(owner, &slot, b"x"), Err(VfsError::NoSpace));
        assert_eq!(recreated.seek(owner, &slot, 0, 1), Ok(0));
        drop(source);
        assert_eq!(recreated.write(owner, &slot, b"new"), Ok(3));
        drop(dest); drop(recreated);
        slot.with(owner, |ws| {
            assert_eq!(ws.fs.stats().open_handles, 0);
            assert_eq!(ws.metadata.len(), 2); // blocked directory, recreated file
            assert_eq!(ws.fs.nodes.len(), 2);
            Ok(())
        }).unwrap();
    }

    #[test]
    fn stable_inode_lease_bound_is_checked_before_creation() {
        let (owner, _, _) = identities();
        let slot = WorkspaceSlot::new(owner).unwrap();
        slot.admit(owner).unwrap();
        let mut leases = Vec::new();
        leases.push(slot.open(owner, String::from("same"), 3|4, 0o600).unwrap());
        for _ in 1..MAX_OPEN_LEASES {
            leases.push(slot.open(owner, String::from("same"), 1, 0).unwrap());
        }
        assert!(matches!(slot.open(owner, String::from("new"), 3|4, 0o600), Err(VfsError::NoSpace)));
        assert_eq!(slot.with(owner, |ws| ws.access(owner, "new", 0)), Err(VfsError::NotFound));
        leases.pop();
        assert!(slot.open(owner, String::from("new"), 3|4, 0o600).is_ok());
    }

    #[test]
    fn exclusive_create_truncate_append_and_private_metadata_are_real() {
        let (owner, child, other) = identities();
        let slot = WorkspaceSlot::new(owner).unwrap();
        slot.admit(owner).unwrap();
        let path = || String::from("new");
        let open = |flags, mode| slot.open(owner, path(), flags, mode);
        assert!(matches!(open(3 | 4 | 32, 0o400), Err(VfsError::PermissionDenied)));
        assert!(matches!(open(1, 0), Err(VfsError::NotFound)));
        let first = open(3 | 4 | 32, 0o600).unwrap();
        assert_eq!(first.write(owner, &slot, b"abc"), Ok(3));
        let metadata = slot.with(owner, |ws| ws.metadata_v1(owner, "new")).unwrap();
        let inode = u64::from_le_bytes(metadata[0..8].try_into().unwrap());
        assert_ne!(inode, 0);
        assert_eq!(u64::from_le_bytes(metadata[8..16].try_into().unwrap()), owner.wire() as u64);
        assert_eq!(u64::from_le_bytes(metadata[16..24].try_into().unwrap()), 3);
        assert_eq!(u16::from_le_bytes(metadata[24..26].try_into().unwrap()), 0o600);
        assert_eq!(u16::from_le_bytes(metadata[26..28].try_into().unwrap()), 1);
        assert_eq!(&metadata[28..], &[0; 4]);
        assert_eq!(slot.with(other, |ws| ws.metadata_v1(other, "new")), Err(VfsError::PermissionDenied));
        assert!(matches!(open(3 | 4 | 8 | 32, 0o600), Err(VfsError::AlreadyExists)));
        assert_eq!(slot.with(owner, |ws| ws.metadata_v1(owner, "new")), Ok(metadata));
        let append_a = open(2 | 16, 0).unwrap();
        let append_b = open(2 | 16, 0).unwrap();
        assert_eq!(append_a.seek(owner, &slot, 0, 0), Ok(0));
        assert_eq!(append_a.write(owner, &slot, b"de"), Ok(2));
        assert_eq!(append_b.write(child, &slot, b"f"), Ok(1));
        assert_eq!(first.seek(owner, &slot, 0, 0), Ok(0));
        let mut bytes = [0; 6];
        assert_eq!(first.read(owner, &slot, &mut bytes), Ok(6));
        assert_eq!(&bytes, b"abcdef");
        slot.with(owner, |ws| ws.chmod(owner, "new", 0o400)).unwrap();
        assert!(matches!(open(2 | 8, 0), Err(VfsError::PermissionDenied)));
        assert_eq!(first.seek(owner, &slot, 0, 0), Ok(0));
        assert_eq!(first.read(owner, &slot, &mut bytes), Ok(6));
        assert_eq!(&bytes, b"abcdef");
        slot.with(owner, |ws| ws.chmod(owner, "new", 0o600)).unwrap();
        let trunc = open(2 | 8, 0).unwrap();
        let truncated = slot.with(owner, |ws| ws.metadata_v1(owner, "new")).unwrap();
        assert_eq!(u64::from_le_bytes(truncated[0..8].try_into().unwrap()), inode);
        assert_eq!(u64::from_le_bytes(truncated[16..24].try_into().unwrap()), 0);
        assert_eq!(trunc.write(owner, &slot, b"fresh"), Ok(5));
        assert_eq!(first.seek(owner, &slot, 0, 0), Ok(0));
        assert_eq!(first.read(owner, &slot, &mut bytes), Ok(5));
        assert_eq!(&bytes[..5], b"fresh");
    }

    #[test]
    fn private_open_description_shares_cursor_and_enforces_current_modes() {
        let (owner, child, other) = identities();
        let slot = WorkspaceSlot::new(owner).unwrap();
        let foreign = WorkspaceSlot::new(other).unwrap();
        slot.admit(owner).unwrap();
        foreign.admit(other).unwrap();
        slot.with(owner, |ws| ws.create(owner, "data", FileType::File, 0o600)).unwrap();
        slot.with(owner, |ws| ws.write_at(owner, "data", 0, b"abcdef")).unwrap();
        let fd = slot.open(owner, String::from("data"), 3, 0).unwrap();
        let dup = fd.clone();
        let independent = slot.open(child, String::from("data"), 1, 0).unwrap();
        let mut bytes = [0; 2];
        assert_eq!(fd.read(owner, &slot, &mut bytes), Ok(2));
        assert_eq!(&bytes, b"ab");
        assert_eq!(dup.read(child, &slot, &mut bytes), Ok(2));
        assert_eq!(&bytes, b"cd");
        assert_eq!(independent.read(child, &slot, &mut bytes), Ok(2));
        assert_eq!(&bytes, b"ab");
        assert_eq!(independent.write(child, &slot, b"x"), Err(VfsError::PermissionDenied));
        assert_eq!(fd.read(other, &foreign, &mut bytes), Err(VfsError::PermissionDenied));
        assert_eq!(fd.seek(owner, &slot, -1, 2), Ok(5));
        slot.with(owner, |ws| ws.chmod(owner, "data", 0o400)).unwrap();
        assert_eq!(dup.write(child, &slot, b"x"), Err(VfsError::PermissionDenied));
        slot.with(owner, |ws| ws.chmod(owner, "data", 0o600)).unwrap();
        assert_eq!(dup.write(child, &slot, b"!"), Ok(1));
        assert_eq!(fd.seek(owner, &slot, 0, 0), Ok(0));
        drop(fd);
        assert_eq!(dup.read(child, &slot, &mut bytes), Ok(2));
        assert_eq!(&bytes, b"ab");
        let weak = Arc::downgrade(&slot.0);
        slot.with(owner, |ws| { assert_eq!(ws.fs.stats().open_handles, 2); Ok(()) }).unwrap();
        drop(slot);
        assert!(weak.upgrade().is_some());
        drop(dup); drop(independent);
        assert!(weak.upgrade().is_none());
    }

    #[test]
    fn exact_slot_has_one_admission_and_last_owner_retires_workspace() {
        let (owner, child, other) = identities();
        let root = WorkspaceSlot::new(owner).unwrap();
        let inherited = root.clone();
        let independent = WorkspaceSlot::new(other).unwrap();
        // An empty slot is already bound to its minted owner; no first-use claiming.
        assert_eq!(root.admit(other), Err(VfsError::PermissionDenied));
        // Empty slots never recover data from another lineage.
        assert_eq!(independent.with(other, |ws| ws.access(other, "file", 0)), Err(VfsError::PermissionDenied));
        root.admit(owner).unwrap();
        assert_eq!(inherited.admit(child), Err(VfsError::AlreadyExists));
        inherited.with(child, |ws| ws.create(child, "file", FileType::File, 0o600)).unwrap();
        root.with(owner, |ws| ws.write_at(owner, "file", 0, b"private")).unwrap();
        assert_eq!(root.with(other, |ws| ws.access(other, "file", R)), Err(VfsError::PermissionDenied));
        independent.admit(other).unwrap();
        assert_eq!(independent.with(other, |ws| ws.access(other, "file", 0)), Err(VfsError::NotFound));
        let weak = Arc::downgrade(&root.0);
        drop(root);
        assert!(weak.upgrade().is_some());
        let mut bytes = [0; 7];
        assert_eq!(inherited.with(child, |ws| ws.read_at(child, "file", 0, &mut bytes)), Ok(7));
        assert_eq!(&bytes, b"private");
        drop(inherited);
        assert!(weak.upgrade().is_none());
    }

    #[test]
    fn inherited_lineage_uses_actual_data_independent_lineage_is_not_admitted() {
        let (owner, child, other) = identities();
        let mut ws = OwnedWorkspace::admit(owner);
        ws.create(owner, "repo", FileType::Directory, 0o700).unwrap();
        ws.create(child, "repo/config.lock", FileType::File, 0o600).unwrap();
        assert_eq!(ws.write_at(child, "repo/config.lock", 0, b"config"), Ok(6));
        let object = ws.stat(owner, "repo/config.lock").unwrap();
        assert_eq!(object.metadata, Metadata { owner, mode: Mode(0o600) });
        assert_eq!(object.stat.size, 6);
        let mut bytes = [0; 6];
        assert_eq!(ws.read_at(child, "repo/config.lock", 0, &mut bytes), Ok(6));
        assert_eq!(&bytes, b"config");
        assert_eq!(ws.stat(other, ""), Err(VfsError::PermissionDenied));
        assert_eq!(ws.stat(other, "repo/config.lock"), Err(VfsError::PermissionDenied));
        assert_eq!(ws.access(other, "repo/config.lock", 0), Err(VfsError::PermissionDenied));
        assert_eq!(ws.read_at(other, "repo/config.lock", 0, &mut bytes), Err(VfsError::PermissionDenied));
        assert_eq!(ws.write_at(other, "repo/config.lock", 0, b"no"), Err(VfsError::PermissionDenied));
        assert_eq!(ws.create(other, "repo/new", FileType::File, 0o600), Err(VfsError::PermissionDenied));
        assert_eq!(ws.create(other, "repo/newdir", FileType::Directory, 0o700), Err(VfsError::PermissionDenied));
        assert_eq!(ws.chmod(other, "repo/config.lock", 0o644), Err(VfsError::PermissionDenied));
        assert_eq!(ws.rename(other, "repo/config.lock", "repo/config"), Err(VfsError::PermissionDenied));
        assert_eq!(ws.remove(other, "repo/config.lock", FileType::File), Err(VfsError::PermissionDenied));
        assert_eq!(ws.remove(other, "repo", FileType::Directory), Err(VfsError::PermissionDenied));
        assert_eq!(ws.readdir(other, "repo"), Err(VfsError::PermissionDenied));
        assert_eq!(ws.stat(owner, "repo/config.lock"), Ok(object));
        assert_eq!(ws.read_at(owner, "repo/config.lock", 0, &mut bytes), Ok(6));
        assert_eq!(&bytes, b"config");
        assert_eq!(ws.fs.stats().open_handles, 0);
    }

    #[test]
    fn mode_changes_effectively_authorize_io_not_only_reported_metadata() {
        let (owner, child, _) = identities();
        let mut ws = OwnedWorkspace::admit(owner);
        ws.create(owner, "file", FileType::File, 0o644).unwrap();
        ws.write_at(owner, "file", 0, b"abcdef").unwrap();
        ws.chmod(child, "file", 0o444).unwrap();
        assert_eq!(ws.stat(owner, "file").unwrap().metadata.mode, Mode(0o444));
        assert_eq!(ws.access(owner, "file", R), Ok(()));
        assert_eq!(ws.access(owner, "file", W), Err(VfsError::PermissionDenied));
        assert_eq!(ws.write_at(owner, "file", 0, b"no"), Err(VfsError::PermissionDenied));
        let mut bytes = [0; 6];
        assert_eq!(ws.read_at(child, "file", 0, &mut bytes), Ok(6));
        assert_eq!(&bytes, b"abcdef");
        ws.chmod(owner, "file", 0o200).unwrap();
        assert_eq!(ws.read_at(owner, "file", 0, &mut bytes), Err(VfsError::PermissionDenied));
        assert_eq!(ws.write_at(child, "file", 2, b"XY"), Ok(2));
        ws.chmod(owner, "file", 0).unwrap();
        assert_eq!(ws.read_at(owner, "file", 0, &mut bytes), Err(VfsError::PermissionDenied));
        assert_eq!(ws.write_at(owner, "file", 0, b"no"), Err(VfsError::PermissionDenied));
        assert_eq!(ws.access(owner, "file", 0), Ok(()));
        // Owner mode changes remain allowed when file contents are inaccessible.
        ws.chmod(owner, "file", 0o600).unwrap();
        let before = ws.stat(owner, "file").unwrap();
        for (invalid, error) in [
            (0o640, VfsError::Unsupported), // distinct group class
            (0o755, VfsError::Unsupported), // executable data file
            (0o4600, VfsError::InvalidInput), // set-id
        ] {
            assert_eq!(ws.chmod(owner, "file", invalid), Err(error));
            assert_eq!(ws.stat(owner, "file"), Ok(before));
        }
        assert_eq!(ws.access(owner, "file", X), Err(VfsError::Unsupported));
        assert_eq!(ws.read_at(owner, "file", 0, &mut bytes), Ok(6));
        assert_eq!(&bytes, b"abXYef");
        assert_eq!(ws.fs.stats().open_handles, 0);
    }

    #[test]
    fn directories_enforce_search_and_parent_write_before_mutations() {
        let (owner, child, _) = identities();
        let mut ws = OwnedWorkspace::admit(owner);
        ws.create(owner, "dir", FileType::Directory, 0o700).unwrap();
        ws.create(owner, "dir/file", FileType::File, 0o600).unwrap();
        ws.write_at(owner, "dir/file", 0, b"ok").unwrap();
        ws.chmod(owner, "dir", 0o600).unwrap();
        assert_eq!(ws.stat(child, "dir/file"), Err(VfsError::PermissionDenied));
        assert_eq!(ws.readdir(child, "dir"), Err(VfsError::PermissionDenied));
        assert_eq!(ws.create(child, "dir/new", FileType::File, 0o600), Err(VfsError::PermissionDenied));
        assert_eq!(ws.rename(child, "dir/file", "file"), Err(VfsError::PermissionDenied));
        ws.chmod(owner, "dir", 0o500).unwrap();
        assert_eq!(ws.readdir(child, "dir").unwrap().len(), 1);
        assert_eq!(ws.access(owner, "dir/file", R), Ok(()));
        assert_eq!(ws.create(child, "dir/new", FileType::File, 0o600), Err(VfsError::PermissionDenied));
        assert_eq!(ws.remove(child, "dir/file", FileType::File), Err(VfsError::PermissionDenied));
        assert_eq!(ws.rename(child, "dir/file", "file"), Err(VfsError::PermissionDenied));
        ws.create(owner, "outside", FileType::File, 0o600).unwrap();
        assert_eq!(ws.rename(child, "outside", "dir/new"), Err(VfsError::PermissionDenied));
        ws.chmod(owner, "dir", 0o700).unwrap();
        let file = ws.stat(owner, "dir/file").unwrap();
        ws.rename(child, "dir", "moved").unwrap();
        assert_eq!(ws.stat(owner, "moved/file"), Ok(file));
        assert_eq!(ws.stat(owner, "dir/file"), Err(VfsError::NotFound));
        // A nonempty directory is not retired from the metadata table on failure.
        assert_eq!(ws.remove(owner, "moved", FileType::Directory), Err(VfsError::DirectoryNotEmpty));
        assert_eq!(ws.stat(owner, "moved/file"), Ok(file));
        ws.remove(owner, "moved/file", FileType::File).unwrap();
        ws.remove(owner, "moved", FileType::Directory).unwrap();
        assert_eq!(ws.stat(owner, "moved"), Err(VfsError::NotFound));
        assert_eq!(ws.metadata.len(), 1); // only outside remains
    }

    #[test]
    fn mode_identity_follows_rename_and_recreation_gets_new_inode() {
        let (owner, child, _) = identities();
        let mut ws = OwnedWorkspace::admit(owner);
        ws.create(owner, "old", FileType::File, 0o600).unwrap();
        ws.write_at(owner, "old", 0, b"old").unwrap();
        let original = ws.stat(owner, "old").unwrap();
        ws.create(owner, "target", FileType::File, 0o444).unwrap();
        let target = ws.stat(owner, "target").unwrap();
        assert_eq!(ws.rename(child, "old", "target"), Err(VfsError::AlreadyExists));
        assert_eq!(ws.stat(owner, "old"), Ok(original));
        assert_eq!(ws.stat(owner, "target"), Ok(target));
        ws.rename(child, "old", "new").unwrap();
        assert_eq!(ws.stat(owner, "new"), Ok(original));
        ws.remove(child, "new", FileType::File).unwrap();
        ws.create(child, "new", FileType::File, 0o400).unwrap();
        let replacement = ws.stat(owner, "new").unwrap();
        assert_ne!(replacement.inode, original.inode);
        assert_eq!(replacement.metadata, Metadata { owner, mode: Mode(0o400) });
        assert_eq!(replacement.stat.size, 0);
        assert_eq!(ws.chmod(owner, "", 0o777), Err(VfsError::PermissionDenied));
        assert_eq!(ws.remove(owner, "", FileType::Directory), Err(VfsError::InvalidPath));
        assert_eq!(ws.rename(owner, "", "root"), Err(VfsError::InvalidPath));
    }

    #[test]
    fn bounded_workspace_rejects_invalid_paths_modes_and_growth_without_mutation() {
        let (owner, _, _) = identities();
        let mut ws = OwnedWorkspace::admit(owner);
        for bad in ["/absolute", "a//b", ".", "..", "a/../b", "a\0b", ""] {
            assert_eq!(ws.create(owner, bad, FileType::File, 0o600), Err(VfsError::InvalidPath));
        }
        assert_eq!(ws.create(owner, &"a".repeat(65), FileType::File, 0o600), Err(VfsError::InvalidPath));
        assert_eq!(ws.create(owner, "badmode", FileType::File, 0o640), Err(VfsError::Unsupported));
        assert!(ws.metadata.is_empty());
        ws.create(owner, "file", FileType::File, 0o600).unwrap();
        ws.write_at(owner, "file", 0, b"x").unwrap();
        let before = ws.stat(owner, "file").unwrap();
        assert_eq!(ws.write_at(owner, "file", MAX_BYTES, b"x"), Err(VfsError::NoSpace));
        assert_eq!(ws.write_at(owner, "file", u64::MAX, b"x"), Err(VfsError::FileTooBig));
        assert_eq!(ws.stat(owner, "file"), Ok(before));
        for n in 1..MAX_NODES {
            ws.create(owner, &alloc::format!("f{}", n), FileType::File, 0o600).unwrap();
        }
        assert_eq!(ws.create(owner, "too-many", FileType::File, 0o600), Err(VfsError::NoSpace));
        assert_eq!(ws.readdir(owner, "").unwrap().len(), MAX_NODES);
        assert_eq!(ws.fs.stats().bytes, 1);
        assert_eq!(ws.fs.stats().open_handles, 0);
    }

    #[test]
    fn directory_rename_cannot_make_descendants_unaddressable() {
        let (owner, _, _) = identities();
        let mut ws = OwnedWorkspace::admit(owner);
        let a = "a".repeat(63);
        let b = "b".repeat(63);
        let c = "c".repeat(63);
        let d = "d".repeat(63);
        ws.create(owner, "x", FileType::Directory, 0o700).unwrap();
        let first = alloc::format!("x/{a}");
        let second = alloc::format!("{first}/{b}");
        let third = alloc::format!("{second}/{c}");
        let file = alloc::format!("{third}/{d}"); // slightly over 255 with x
        ws.create(owner, &first, FileType::Directory, 0o700).unwrap();
        ws.create(owner, &second, FileType::Directory, 0o700).unwrap();
        ws.create(owner, &third, FileType::Directory, 0o700).unwrap();
        // Keep the relative path within 255 before requesting longer rename.
        let leaf = alloc::format!("{third}/{}", &d[..60]);
        assert!(leaf.len() <= 255 && file.len() > 255);
        ws.create(owner, &leaf, FileType::File, 0o600).unwrap();
        let before = ws.stat(owner, &leaf).unwrap();
        assert_eq!(ws.rename(owner, "x", "longer-name"), Err(VfsError::InvalidPath));
        assert_eq!(ws.stat(owner, &leaf), Ok(before));
    }
}
