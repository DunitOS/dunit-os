use alloc::vec::Vec;

use crate::clock;
use crate::drivers::block::{self, BlockDeviceInfo};
use crate::fs::vfs::{
    DirEntry, FileHandle, FileStat, FileSystem, OpenFlags, Result,
    VirtualFileSystem,
};

include!("dunitfs_format.rs");
#[path = "dunitfs_file.rs"]
mod file;
#[path = "dunitfs_io.rs"]
mod io;
#[path = "dunitfs_metadata.rs"]
mod metadata;
pub(crate) use metadata::{PreparedFormat, PreparedSeededV3};
pub(crate) use wire::V3_MAX_BLOCKS;
pub use metadata::{format, fsck, locate_dunit_partition};
#[path = "dunitfs_publication.rs"]
mod publication;
use publication::FrozenPublication;
#[cfg(feature = "boot-smoke-tests")]
#[path = "dunitfs_smoke.rs"]
mod smoke;
#[cfg(feature = "boot-smoke-tests")]
pub use smoke::smoke_self_test;

/// Boot-published owned backend; VFS and open descriptions retain the same lock.
static MOUNTED_FS: crate::sync::OnceCell<alloc::sync::Arc<crate::sync::SpinLock<DunitFs>>> = crate::sync::OnceCell::new();

pub fn is_mounted() -> bool { MOUNTED_FS.get().is_some() }

pub(crate) const MANAGED_ROOT_MARKER:&str="/system/share/dunit-managed-root.v1";
pub(crate) const NETWORK_ROOT_MARKER:&str="/system/share/dunit-network.v1";

pub(crate) fn managed_grant(data:&alloc::sync::Arc<crate::sync::SpinLock<DunitFs>>) -> Result<alloc::sync::Arc<super::file_cap::FileCapability>> {
    super::file_cap::FileCapability::open_managed_root(data.clone(),0)
}

#[path = "dunitfs_authority.rs"]
mod authority;
use authority::{ManagedDomains, WriteAuthority};

struct OpenHandle {
    node: usize,
    offset: usize,
    flags: OpenFlags,
    authority: WriteAuthority,
}

pub struct DunitFs {
    device: BlockDeviceInfo,
    partition_start: u64,
    geom: Geometry,
    generation: u64,
    active_slot: u32,
    published_superblock: u64,
    // Read-only recovery needs the surviving nodes, so it releases the slot image.
    slot_image: Vec<u8>,
    nodes: Vec<Option<Node>>,
    handles: Vec<(FileHandle, OpenHandle)>,
    managed_domains: ManagedDomains,
    next_handle: FileHandle,
    dirty: bool,
    /// A v3 payload transfer may have reached media even when its syscall
    /// failed before any metadata became dirty. Keep the ordering obligation
    /// until a successful barrier or a full metadata publication.
    payload_needs_barrier: bool,
    /// Деградированный монтаж (fsck/recovery, M5 item 5): слот физически цел, но
    /// часть узлов отброшена как битые. Любая мутация запрещена — ФС read-only.
    read_only: bool,
    /// The v3 slot image and publication bytes are immutable while this exists.
    publication: Option<FrozenPublication>,
    installed_anchors_pinned: bool,
    /// An error requires an explicit fsync before another mutator may proceed.
    publication_failed: bool,
    readahead: io::ReadAheadCache,
}

static NEXT_DUNITFS_CACHE_ID: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(1);
pub fn mount_global(
    vfs: &mut VirtualFileSystem,
    path: &str,
    device: BlockDeviceInfo,
    partition_start: u64,
    partition_blocks: u64,
) -> core::result::Result<(), DunitFsError> {
    if MOUNTED_FS.get().is_some() { return Err(DunitFsError::AlreadyMounted); }
    let mut backend = DunitFs::load(device, partition_start, partition_blocks)?;
    // A managed-profile System must never be mounted writable as an ordinary
    // legacy volume (including default auto-mount and manual mount).
    for marker in [MANAGED_ROOT_MARKER,NETWORK_ROOT_MARKER]{
        match backend.stat(marker) {
            Err(VfsError::NotFound) => {},
            _ => return Err(DunitFsError::Vfs(VfsError::PermissionDenied)),
        }
    }
    backend.seal_managed_domains();
    let fs = alloc::sync::Arc::try_new(crate::sync::SpinLock::new(backend))
        .map_err(|_| DunitFsError::OutOfMemory)?;
    vfs.mount(path, fs.clone()).map_err(DunitFsError::Vfs)?;
    MOUNTED_FS.set(fs).map_err(|_| DunitFsError::AlreadyMounted)?;
    Ok(())
}

/// Keep the two opt-in System layouts distinct. The legacy mode checks its
/// archive mirror; session-v1 uses a versioned installed layout instead.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum InstalledProfile {
    Legacy,
    SessionV1,
}

pub(crate) struct InstalledVolumes {
    pub(crate) system: DunitFs,
    data: DunitFs,
}

impl InstalledVolumes {
    /// Resolve and verify both partitions before any namespace is exposed.
    /// GPT and DunitFS CRCs check consistency, not program trust.
    pub(crate) fn load(
        selected: crate::storage::boot_disk::SystemPartition,
        profile: InstalledProfile,
    ) -> core::result::Result<Self, &'static str> {
        let data = selected.data.map_err(|error| error.reason())?;
        if selected.device.readonly {
            return Err("data-read-only-device");
        }
        let partition = selected.partition;
        let mut system = match profile {
            InstalledProfile::Legacy => DunitFs::load(selected.device, partition.first_lba, partition.blocks()),
            InstalledProfile::SessionV1 => {
                DunitFs::load_session_system(selected.device, partition.first_lba, partition.blocks())
            }
        }.map_err(|error| match error {
            DunitFsError::OutOfMemory => "system-metadata-memory",
            DunitFsError::CorruptMetadata | DunitFsError::InvalidAllocationBitmap
                if profile == InstalledProfile::SessionV1 => "system-degraded",
            _ => "system-filesystem",
        })?;
        if profile == InstalledProfile::Legacy {
            if system.read_only {
                return Err("system-degraded");
            }
            verify_legacy_system(&mut system)?;
            for marker in [MANAGED_ROOT_MARKER,NETWORK_ROOT_MARKER]{
                match system.stat(marker) {
                    Err(VfsError::NotFound) => {},
                    _ => return Err("managed-root-requires-session-init"),
                }
            }
            system.read_only = true;
            system.slot_image = Vec::new();
        }
        debug_assert!(system.read_only);

        let mut data = DunitFs::load_installed_data(selected.device, data.first_lba, data.blocks())
            .map_err(|error| match error {
                DunitFsError::OutOfMemory => "data-metadata-memory",
                DunitFsError::CorruptMetadata => "data-degraded",
                DunitFsError::InvalidAllocationBitmap => "data-allocation",
                DunitFsError::UnsupportedOrdering => "data-ordering",
                _ => "data-filesystem",
            })?;
        if profile == InstalledProfile::SessionV1 {
            data.pin_installed_anchors().map_err(|_| "data-layout")?;
        }
        Ok(Self { system, data })
    }

    pub(crate) fn publish_session(self) -> core::result::Result<(), &'static str> {
        self.publish(VirtualFileSystem::publish_installed_session, |_| Ok(()))
    }

    pub(crate) fn configure_managed_root(&mut self, root:&str)->Result<()> {
        self.data.configure_managed_domains(&[root])
    }
    pub(crate) fn publish_session_prepared(self, prepare: impl FnOnce(&alloc::sync::Arc<crate::sync::SpinLock<DunitFs>>) -> core::result::Result<(), &'static str>) -> core::result::Result<(), &'static str> {
        self.publish(VirtualFileSystem::publish_installed_session, prepare)
    }

    fn publish(
        self,
        publish: impl FnOnce(
            &mut VirtualFileSystem, super::vfs::Backend, super::vfs::Backend,
        ) -> Result<()>,
        prepare: impl FnOnce(&alloc::sync::Arc<crate::sync::SpinLock<DunitFs>>) -> core::result::Result<(), &'static str>,
    ) -> core::result::Result<(), &'static str> {
        use alloc::sync::Arc;
        use crate::sync::SpinLock;
        let data = Arc::try_new(SpinLock::new(self.data)).map_err(|_| "data-backend-memory")?;
        let system = Arc::try_new(SpinLock::new(self.system)).map_err(|_| "system-backend-memory")?;
        prepare(&data)?;
        data.lock().seal_managed_domains();
        system.lock().seal_managed_domains();
        let mut vfs = crate::fs::vfs::get_vfs().ok_or("vfs-unavailable")?;
        if MOUNTED_FS.get().is_some() {
            return Err("vfs-already-mounted");
        }
        publish(&mut vfs, system, data.clone()).map_err(|_| "vfs-layout")?;
        // Called before APs/userspace, with the VFS lock held. With no other
        // publisher the checked empty cell must accept the live Data backend.
        if MOUNTED_FS.set(data).is_err() {
            unreachable!("installed root has a concurrent publisher");
        }
        Ok(())
    }
}

pub(crate) fn activate_installed(
    selected: crate::storage::boot_disk::SystemPartition,
) -> core::result::Result<(), &'static str> {
    InstalledVolumes::load(selected, InstalledProfile::Legacy)?
        .publish(VirtualFileSystem::publish_installed_root, |_| Ok(()))
}

fn verify_legacy_system(system: &mut DunitFs) -> core::result::Result<(), &'static str> {
    for path in ["app", "assets", "system", "dev", "tmp", "persist"] {
        if !system.stat(path).is_ok_and(|stat| stat.file_type == FileType::Directory) {
            return Err("system-layout");
        }
    }
    let archive = crate::initrd::get_initrd().ok_or("no-recovery-archive")?;
    let mut has_app = false;
    for entry in archive.entries() {
        let path = entry.name.trim_start_matches('/');
        if path == "app/init" || super::memfs::MemFs::boot_service_path(path) {
            continue;
        }
        if !system.stat(path).is_ok_and(|stat| {
            stat.file_type == FileType::File && stat.size == entry.data.len()
        }) {
            return Err("system-payload");
        }
        has_app |= path.starts_with("app/") && !entry.data.is_empty();
    }
    if !has_app {
        return Err("system-payload");
    }
    Ok(())
}

/// The only fsck target exposed in an activated opt-in namespace. Explicit
/// and automatic archive recovery have no mounted Data and never scan disks
/// for an implicit substitute.
pub(crate) fn installed_data_partition() -> Option<(BlockDeviceInfo, u64, u64)> {
    let fs = MOUNTED_FS.get()?.lock();
    Some((fs.device, fs.partition_start, fs.geom.total_blocks))
}

pub fn auto_mount(vfs: &mut VirtualFileSystem) -> bool {
    if MOUNTED_FS.get().is_some() {
        return true;
    }

    let mut devices = [None; 8];
    let count = block::snapshot(&mut devices);
    for device in devices[..count].iter().flatten().copied() {
        let Ok(table) = crate::storage::gpt::read(device) else {
            continue;
        };
        for partition in table.partitions.iter().flatten() {
            // GPT policy (M5 item 1): только Dunit-разделы (System/Data) —
            // кандидаты на корень DunitFS. Чужие разделы отсеиваются по type GUID
            // ещё до чтения суперблока.
            let kind = crate::storage::policy::classify(&partition.type_guid);
            if !kind.is_dunitfs() {
                continue;
            }
            let result = mount_global(
                vfs,
                "/persist",
                device,
                partition.first_lba,
                partition.blocks(),
            );
            if result == Err(DunitFsError::OutOfMemory) {
                crate::serial_write("[DUNITFS] auto-mount failed on ");
                crate::serial_write(device.name);
                crate::serial_write(": ");
                crate::serial_write(DunitFsError::OutOfMemory.as_str());
                crate::serial_write("\r\n");
            }
            if result.is_ok() {
                crate::serial_write("[GPT-POLICY] matched kind=");
                crate::serial_write(kind.as_str());
                crate::serial_write("\r\n");
                crate::serial_write("[DUNITFS] auto-mounted ");
                crate::serial_write(device.name);
                crate::serial_write(" kind=");
                crate::serial_write(kind.as_str());
                crate::serial_write(" at /persist\r\n");
                return true;
            }
        }
    }
    false
}
impl DunitFs {
    /// Only the trusted pre-publication boot owner may configure existing roots.
    pub(crate) fn configure_managed_domains(&mut self, roots: &[&str]) -> Result<()> {
        if self.geom.version != Version::V3 || self.read_only || self.managed_domains.is_sealed()
            || self.managed_domains.is_configured() || !self.handles.is_empty() {
            return Err(VfsError::PermissionDenied);
        }
        let table = ManagedDomains::prepare(roots)?;
        for path in roots {
            let index = self.node_index(path).ok_or(VfsError::NotFound)?;
            if self.nodes[index].as_ref().unwrap().file_type != FileType::Directory {
                return Err(VfsError::NotADirectory);
            }
        }
        self.managed_domains = table;
        Ok(())
    }
    /// A backend description, not a userspace handle. No public path can mint this.
    pub(crate) fn open_managed_root(&mut self, domain: usize) -> Result<FileHandle> {
        if self.managed_domains.is_sealed() { return Err(VfsError::PermissionDenied); }
        let path = owned_path(self.managed_domains.root(domain)?)?;
        self.cap_open_authorized(&path, OpenFlags::READ_WRITE, WriteAuthority::Managed(domain))
    }
    pub(crate) fn seal_managed_domains(&mut self) { self.managed_domains.seal(); }
    fn handle_authority(&self, handle: FileHandle) -> Result<WriteAuthority> {
        let i = self.handle_index(handle).ok_or(VfsError::InvalidDescriptor)?;
        Ok(self.handles[i].1.authority)
    }
    fn child_authority(&self, parent: FileHandle, flags: OpenFlags) -> Result<WriteAuthority> {
        let i = self.handle_index(parent).ok_or(VfsError::InvalidDescriptor)?;
        let h = &self.handles[i].1;
        if matches!(h.authority, WriteAuthority::Managed(_)) &&
            (!flags.is_valid() || flags.can_read() && !h.flags.can_read()
            || (flags.can_write() || flags.create() || flags.trunc()) && !h.flags.can_write()) {
            return Err(VfsError::PermissionDenied);
        }
        Ok(h.authority)
    }
    fn cap_open_authorized(&mut self, path: &str, flags: OpenFlags, authority: WriteAuthority) -> Result<FileHandle> {
        if matches!(authority, WriteAuthority::Managed(_)) && !flags.is_valid() { return Err(VfsError::PermissionDenied); }
        let mutating = flags.can_write() || flags.create() || flags.trunc();
        if mutating { self.check_writable_access()?; }
        let clean = Self::clean(path);
        self.managed_domains.authorize(clean, authority, mutating)?;
        let node = if clean.is_empty() { usize::MAX } else { self.node_index(clean).ok_or(VfsError::NotFound)? };
        self.reserve_handle()?;
        Ok(self.publish_handle(node, 0, flags, authority))
    }
    fn authorize_node_mutation(&self, index: usize, authority: WriteAuthority) -> Result<()> {
        let node = self.nodes.get(index).and_then(Option::as_ref).ok_or(VfsError::NotFound)?;
        self.managed_domains.mutation(&node.path, authority, false)
    }

    /// Protect the two real directories published as mount aliases, even
    /// when a caller obtains the same node through /persist or a file handle.
    /// This is adopted only by the explicit session profile; no write on load.
    pub(super) fn pin_installed_anchors(&mut self) -> core::result::Result<(), DunitFsError> {
        for path in ["users", "var"] {
            if !self.stat(path).is_ok_and(|stat| stat.file_type == FileType::Directory) {
                return Err(DunitFsError::CorruptMetadata);
            }
        }
        self.installed_anchors_pinned = true;
        Ok(())
    }

    fn check_installed_anchor_change(&self, path: &str) -> Result<()> {
        if self.installed_anchors_pinned && matches!(path, "users" | "var") {
            Err(VfsError::PermissionDenied)
        } else {
            Ok(())
        }
    }

    fn capability_path(&self, handle: FileHandle) -> Result<&str> {
        let index = self.handle_index(handle).ok_or(VfsError::InvalidDescriptor)?;
        let node = self.handles[index].1.node;
        if node == usize::MAX {
            return Ok("");
        }
        self.nodes[node].as_ref().map(|n| n.path.as_str()).ok_or(VfsError::NotFound)
    }

    fn exhausted(&self) -> VfsError {
        match self.geom.version {
            Version::V2 => VfsError::IoError,
            Version::V3 => VfsError::NoSpace,
        }
    }

    fn valid_node_path(&self, path: &str) -> bool {
        !path.is_empty() && path.len() <= PATH_SIZE
            && (self.geom.version == Version::V2 || canonical_path(path))
    }

    fn listing<'a>(&'a self, clean: &'a str) -> Result<impl Iterator<Item = &'a Node>> {
        if !clean.is_empty() {
            let index = self.node_index(clean).ok_or(VfsError::NotFound)?;
            if self.nodes[index].as_ref().unwrap().file_type != FileType::Directory {
                return Err(VfsError::NotADirectory);
            }
        }
        Ok(self.nodes.iter().flatten().filter(move |node| is_direct_child(clean, &node.path)))
    }

    fn read_listing(&self, clean: &str, strict_names: bool) -> Result<Vec<DirEntry>> {
        let mut entries = Vec::new();
        let count = self.listing(clean)?.count();
        entries.try_reserve_exact(count).map_err(|_| VfsError::OutOfMemory)?;
        for node in self.listing(clean)? {
            entries.push(directory_entry(node, strict_names)?);
        }
        Ok(entries)
    }

    /// Запрещает любую мутацию на деградированном (read-only) монтаже. Так
    /// отброшенные при деградации узлы не вытесняются с диска случайной записью.
    fn check_writable_access(&self) -> Result<()> {
        if self.read_only {
            return Err(VfsError::PermissionDenied);
        }
        if self.publication_failed || self.generation == u64::MAX {
            return Err(VfsError::IoError);
        }
        Ok(())
    }

    fn ensure_writable(&mut self) -> Result<()> {
        self.check_writable_access()?;
        if self.publication.is_some() {
            // A freshly reloaded valid split must mirror its newest header
            // before a caller's mutator can overwrite the advertised old slot
            // or reuse blocks. Loading and opening the filesystem do no repair.
            self.commit()?;
        }
        Ok(())
    }

    fn reserve_handle(&mut self) -> Result<()> {
        self.next_handle.checked_add(1).ok_or(VfsError::IoError)?;
        self.handles.try_reserve(1).map_err(|_| VfsError::OutOfMemory)
    }

    fn publish_handle(&mut self, node: usize, offset: usize, flags: OpenFlags, authority: WriteAuthority) -> FileHandle {
        let handle = self.next_handle;
        self.next_handle += 1;
        self.handles.push((handle, OpenHandle { node, offset, flags, authority }));
        handle
    }

    fn write_raw(&mut self, relative: u64, data: &[u8; BLOCK_SIZE]) -> Result<()> {
        self.readahead.invalidate(relative, 1);
        write_partition_block(
            self.device,
            self.partition_start,
            self.geom.total_blocks,
            relative,
            data,
        )
        .map_err(|_| VfsError::IoError)
    }

    fn read_data_block(&self, relative: u64, data: &mut [u8; BLOCK_SIZE]) -> Result<()> {
        read_partition_block(
            self.device,
            self.partition_start,
            self.geom.total_blocks,
            relative,
            data,
        )
        .map_err(|_| VfsError::IoError)
    }

    fn clean(path: &str) -> &str {
        path.trim_matches('/')
    }

    fn node_index(&self, path: &str) -> Option<usize> {
        let clean = Self::clean(path);
        self.nodes
            .iter()
            .position(|entry| entry.as_ref().map(|node| node.path.as_str()) == Some(clean))
    }

    fn free_node_index(&self) -> Option<usize> {
        self.nodes.iter().position(Option::is_none)
    }

    fn parent_exists(&self, path: &str) -> bool {
        let Some(separator) = path.rfind('/') else {
            return true;
        };
        let parent = &path[..separator];
        self.node_index(parent)
            .and_then(|index| self.nodes[index].as_ref())
            .map(|node| node.file_type == FileType::Directory)
            .unwrap_or(false)
    }

    fn handle_index(&self, handle: FileHandle) -> Option<usize> {
        self.handles.iter().position(|entry| entry.0 == handle)
    }

    fn read_node(&mut self, index: usize, offset: usize, output: &mut [u8]) -> Result<usize> {
        let (size, extents, extent_count) = {
            let node = self
                .nodes
                .get(index)
                .and_then(Option::as_ref)
                .ok_or(VfsError::NotFound)?;
            (node.size, node.extents, node.extent_count)
        };
        if offset >= size as usize {
            return Ok(0);
        }
        let length = output.len().min(size as usize - offset);
        let mut done = 0usize;
        while done < length {
            let position = offset + done;
            let logical = (position / BLOCK_SIZE) as u64;
            let within = position % BLOCK_SIZE;
            let (physical, run_blocks) =
                extent_run(&extents[..extent_count], logical).ok_or(VfsError::IoError)?;
            let count = self
                .readahead
                .read_from_run(
                    self.device,
                    self.partition_start,
                    self.geom.total_blocks,
                    physical,
                    run_blocks,
                    within,
                    &mut output[done..length],
                )
                .map_err(|_| VfsError::IoError)?;
            if count == 0 {
                return Err(VfsError::IoError);
            }
            done += count;
        }
        Ok(length)
    }

    fn create_node(&mut self, path: &str, file_type: FileType, authority: WriteAuthority) -> Result<usize> {
        self.check_writable_access()?;
        let clean = Self::clean(path);
        self.managed_domains.mutation(clean, authority, true)?;
        if !self.valid_node_path(clean) || !self.parent_exists(clean) {
            return Err(VfsError::InvalidPath);
        }
        if self.node_index(clean).is_some() {
            return Err(VfsError::AlreadyExists);
        }
        let index = self.free_node_index().ok_or_else(|| self.exhausted())?;
        let path = owned_path(clean)?;
        self.ensure_writable()?;
        let now = clock::monotonic_ns();
        let mode = if file_type == FileType::Directory { DEFAULT_DIR_MODE } else { DEFAULT_FILE_MODE };
        self.nodes[index] = Some(Node {
            path,
            file_type,
            mode,
            size: 0,
            ctime_ns: now,
            mtime_ns: now,
            extents: [(0, 0); MAX_EXTENTS],
            extent_count: 0,
            cache_id: 0,
        });
        self.dirty = true;
        self.commit()?;
        Ok(index)
    }

    fn rename_node(&mut self, old: &str, new: &str, authority: WriteAuthority) -> Result<()> {
        self.check_writable_access()?;
        let old_clean = Self::clean(old);
        let new_clean = Self::clean(new);
        self.managed_domains.mutation(old_clean, authority, true)?;
        self.managed_domains.mutation(new_clean, authority, true)?;
        self.check_installed_anchor_change(old_clean)?;
        self.check_installed_anchor_change(new_clean)?;
        let index = self.node_index(old_clean).ok_or(VfsError::NotFound)?;
        if !self.valid_node_path(new_clean) || descendant(old_clean, new_clean).is_some() {
            return Err(VfsError::InvalidPath);
        }
        if self.node_index(new_clean).is_some() {
            return Err(VfsError::AlreadyExists);
        }
        if !self.parent_exists(new_clean) {
            return Err(VfsError::InvalidPath);
        }
        // Preflight every bounded path and allocation before changing any node.
        // Leave the node indices and cache identities in place for open handles.
        let replacement = owned_path(new_clean)?;
        let mut rewrites = Vec::new();
        if self.nodes[index].as_ref().unwrap().file_type == FileType::Directory {
            for (child_index, entry) in self.nodes.iter().enumerate() {
                let Some(suffix) = entry.as_ref().and_then(|node| descendant(old_clean, &node.path))
                else { continue };
                let replacement = child_path(new_clean, suffix)?;
                rewrites.try_reserve(1).map_err(|_| VfsError::OutOfMemory)?;
                rewrites.push((child_index, replacement));
            }
        }
        self.ensure_writable()?;
        for (child_index, replacement) in rewrites {
            self.nodes[child_index].as_mut().unwrap().path = replacement;
        }
        let node = self.nodes[index].as_mut().unwrap();
        node.path = replacement;
        node.mtime_ns = clock::monotonic_ns();
        self.dirty = true;
        self.commit()
    }

    // Select EOF from the live node without changing the open handle's
    // offset. Only a successful backend write commits its next cursor.
    fn write_handle(&mut self, handle: FileHandle, buf: &[u8], force_append: bool) -> Result<usize> {
        let handle_index = self.handle_index(handle).ok_or(VfsError::InvalidDescriptor)?;
        if !self.handles[handle_index].1.flags.can_write() {
            return Err(VfsError::PermissionDenied);
        }
        let node = self.handles[handle_index].1.node;
        if node == usize::MAX {
            return Err(VfsError::IsADirectory);
        }
        let size = self
            .nodes
            .get(node)
            .and_then(Option::as_ref)
            .ok_or(VfsError::NotFound)?
            .size as usize;
        let offset = if force_append || self.handles[handle_index].1.flags.append() {
            size
        } else {
            self.handles[handle_index].1.offset
        };
        let written = self.write_node(node, offset, buf, self.handles[handle_index].1.authority)?;
        self.handles[handle_index].1.offset = offset + written;
        Ok(written)
    }


    fn remove_file_authorized(&mut self, path: &str, authority: WriteAuthority) -> Result<()> {
        self.check_writable_access()?;
        let clean = Self::clean(path);
        self.managed_domains.mutation(clean, authority, true)?;
        let index = self.node_index(clean).ok_or(VfsError::NotFound)?;
        if self.nodes[index].as_ref().unwrap().file_type != FileType::File {
            return Err(VfsError::IsADirectory);
        }
        self.ensure_writable()?;
        self.trim_extents(index, 0);
        self.nodes[index] = None;
        self.handles.retain(|entry| entry.1.node != index);
        self.dirty = true;
        self.commit()
    }

    fn remove_dir_authorized(&mut self, path: &str, authority: WriteAuthority) -> Result<()> {
        self.check_writable_access()?;
        let clean=Self::clean(path);
        self.managed_domains.mutation(clean, authority, true)?;
        if clean.is_empty(){return Err(VfsError::PermissionDenied);}
        self.check_installed_anchor_change(clean)?;
        let index=self.node_index(clean).ok_or(VfsError::NotFound)?;
        if self.nodes[index].as_ref().unwrap().file_type!=FileType::Directory {return Err(VfsError::NotADirectory);}
        if self.nodes.iter().flatten().any(|n| descendant(clean, &n.path).is_some()) {
            return Err(VfsError::DirectoryNotEmpty);
        }
        self.ensure_writable()?;
        self.nodes[index]=None;
        self.handles.retain(|entry|entry.1.node!=index);
        self.dirty=true;self.commit()
    }

    fn truncate_authorized(&mut self, path: &str, authority: WriteAuthority) -> Result<()> {
        self.check_writable_access()?;
        let clean = Self::clean(path);
        self.managed_domains.mutation(clean, authority, false)?;
        let index = self.node_index(clean).ok_or(VfsError::NotFound)?;
        if self.nodes[index].as_ref().unwrap().file_type != FileType::File {
            return Err(VfsError::IsADirectory);
        }
        self.ensure_writable()?;
        self.trim_extents(index, 0);
        let node = self.nodes[index].as_mut().unwrap();
        node.size = 0;
        node.mtime_ns = clock::monotonic_ns();
        node.cache_id = fresh_cache_id();
        self.dirty = true;
        self.commit()
    }
}

impl FileSystem for DunitFs {
    fn cap_relation(&mut self, source: FileHandle, destination: FileHandle) -> Result<dunit_file_cap_abi::Relation> {
        Ok(dunit_file_cap_abi::Relation::paths(
            self.capability_path(source)?, self.capability_path(destination)?,
        ))
    }

    fn cap_open(&mut self, path: &str, flags: OpenFlags) -> Result<FileHandle> {
        self.cap_open_authorized(path, flags, WriteAuthority::Ambient)
    }

    fn cap_child(&mut self, parent: FileHandle, path: &str, flags: OpenFlags) -> Result<FileHandle> {
        if !super::file_cap::relative(path) {
            return Err(VfsError::InvalidPath);
        }
        if self.stat_handle(parent)?.file_type != FileType::Directory {
            return Err(VfsError::NotADirectory);
        }
        let authority = self.child_authority(parent, flags)?;
        let path = child_path(self.capability_path(parent)?, path)?;
        self.cap_open_authorized(&path, flags, authority)
    }

    fn cap_readdir(&mut self, handle: FileHandle) -> Result<Vec<DirEntry>> {
        self.read_listing(self.capability_path(handle)?, true)
    }

    fn cap_remove(&mut self, handle: FileHandle) -> Result<()> {
        let index = self.handle_index(handle).ok_or(VfsError::InvalidDescriptor)?;
        if !self.handles[index].1.flags.can_write() {
            return Err(VfsError::PermissionDenied);
        }
        let authority = self.handles[index].1.authority;
        let path = self.capability_path(handle)?;
        if path.is_empty() {
            return Err(VfsError::PermissionDenied);
        }
        let path = owned_path(path)?;
        match self.stat_handle(handle)?.file_type {
            FileType::File => self.remove_file_authorized(&path, authority),
            FileType::Directory => self.remove_dir_authorized(&path, authority),
            FileType::Device => Err(VfsError::Unsupported),
        }
    }

    fn cap_move_to(&mut self, source: FileHandle, destination: FileHandle, leaf: &str) -> Result<()> {
        if !super::file_cap::relative(leaf) || leaf.contains('/') {
            return Err(VfsError::InvalidPath);
        }
        for handle in [source, destination] {
            let index = self.handle_index(handle).ok_or(VfsError::InvalidDescriptor)?;
            if !self.handles[index].1.flags.can_write() {
                return Err(VfsError::PermissionDenied);
            }
        }
        let authority = self.handle_authority(source)?;
        if authority != self.handle_authority(destination)? { return Err(VfsError::PermissionDenied); }
        if self.stat_handle(destination)?.file_type != FileType::Directory {
            return Err(VfsError::NotADirectory);
        }
        let old = self.capability_path(source)?;
        if old.is_empty() {
            return Err(VfsError::PermissionDenied);
        }
        let old = owned_path(old)?;
        let new = child_path(self.capability_path(destination)?, leaf)?;
        self.rename_node(&old, &new, authority)
    }

    fn cap_create_child(&mut self, parent: FileHandle, leaf: &str, kind: FileType, flags: OpenFlags) -> Result<FileHandle> {
        if !super::file_cap::relative(leaf) || leaf.contains('/') {
            return Err(VfsError::InvalidPath);
        }
        let index = self.handle_index(parent).ok_or(VfsError::InvalidDescriptor)?;
        if !self.handles[index].1.flags.can_write() {
            return Err(VfsError::PermissionDenied);
        }
        if self.stat_handle(parent)?.file_type != FileType::Directory {
            return Err(VfsError::NotADirectory);
        }
        if kind == FileType::Device {
            return Err(VfsError::Unsupported);
        }
        let authority = self.child_authority(parent, flags)?;
        let path = child_path(self.capability_path(parent)?, leaf)?;
        self.reserve_handle()?;
        let index = self.create_node(&path, kind, authority)?;
        Ok(self.publish_handle(index, 0, flags, authority))
    }

    fn open(&mut self, path: &str, flags: OpenFlags) -> Result<FileHandle> {
        if !flags.is_valid() {
            return Err(VfsError::PermissionDenied);
        }
        if flags.can_write() || flags.create() || flags.trunc() {
            self.check_writable_access()?;
        }
        let clean = Self::clean(path);
        self.managed_domains.authorize(clean, WriteAuthority::Ambient, flags.can_write() || flags.create() || flags.trunc())?;
        // O_EXCL: exclusive create must fail if the path already exists.
        if flags.create() && flags.is_exclusive() && self.node_index(clean).is_some() {
            return Err(VfsError::AlreadyExists);
        }
        self.reserve_handle()?;
        let index = match self.node_index(clean) {
            Some(index) => index,
            None if flags.create() => self.create_node(clean, FileType::File, WriteAuthority::Ambient)?,
            None => return Err(VfsError::NotFound),
        };
        if self.nodes[index].as_ref().unwrap().file_type != FileType::File {
            return Err(VfsError::IsADirectory);
        }
        if flags.trunc() {
            self.truncate(clean)?;
        }
        let offset = if flags.append() {
            self.nodes[index].as_ref().unwrap().size as usize
        } else {
            0
        };
        Ok(self.publish_handle(index, offset, flags, WriteAuthority::Ambient))
    }

    fn read(&mut self, handle: FileHandle, buf: &mut [u8]) -> Result<usize> {
        let handle_index = self.handle_index(handle).ok_or(VfsError::InvalidDescriptor)?;
        if !self.handles[handle_index].1.flags.can_read() {
            return Err(VfsError::PermissionDenied);
        }
        let node = self.handles[handle_index].1.node;
        if node == usize::MAX {
            return Err(VfsError::IsADirectory);
        }
        let offset = self.handles[handle_index].1.offset;
        let read = self.read_node(node, offset, buf)?;
        self.handles[handle_index].1.offset += read;
        Ok(read)
    }

    fn write(&mut self, handle: FileHandle, buf: &[u8]) -> Result<usize> {
        self.write_handle(handle, buf, false)
    }

    fn append_write(&mut self, handle: FileHandle, buf: &[u8]) -> Result<usize> {
        self.write_handle(handle, buf, true)
    }

    fn close(&mut self, handle: FileHandle) -> Result<()> {
        let index = self.handle_index(handle).ok_or(VfsError::InvalidDescriptor)?;
        self.handles.remove(index);
        // Фиксируем отложенные метаданные (размер/экстенты), если они менялись.
        if self.publication.is_some() {
            // A read/open/close of a recovered volume must not repair it.
            // Report an outstanding runtime error rather than hiding it.
            return if self.publication_failed { Err(VfsError::IoError) } else { Ok(()) };
        }
        self.commit()
    }

    fn seek(&mut self, handle: FileHandle, offset: i64, whence: u32) -> Result<u64> {
        let handle_index = self.handle_index(handle).ok_or(VfsError::InvalidDescriptor)?;
        let node = self.handles[handle_index].1.node;
        if node == usize::MAX {
            return Err(VfsError::IsADirectory);
        }
        let size = self
            .nodes
            .get(node)
            .and_then(Option::as_ref)
            .ok_or(VfsError::NotFound)?
            .size as i64;
        let base = match whence {
            0 => 0,                                       // SEEK_SET
            1 => self.handles[handle_index].1.offset as i64, // SEEK_CUR
            2 => size,                                    // SEEK_END
            _ => return Err(VfsError::InvalidPath),
        };
        let new = base.checked_add(offset).ok_or(VfsError::InvalidPath)?;
        if new < 0 {
            return Err(VfsError::InvalidPath);
        }
        self.handles[handle_index].1.offset = new as usize;
        Ok(new as u64)
    }

    fn stat_handle(&mut self, handle: FileHandle) -> Result<FileStat> {
        let handle_index = self.handle_index(handle).ok_or(VfsError::InvalidDescriptor)?;
        let node = self.handles[handle_index].1.node;
        if node==usize::MAX {return Ok(FileStat{file_type:FileType::Directory,size:0});}
        let n = self.nodes[node].as_ref().ok_or(VfsError::NotFound)?;
        Ok(FileStat {
            file_type: n.file_type,
            size: n.size as usize,
        })
    }

    fn fsync(&mut self, handle: FileHandle) -> Result<()> {
        self.handle_index(handle).ok_or(VfsError::InvalidDescriptor)?;
        #[cfg(feature = "boot-smoke-tests")]
        let runtime_commit = (self.dirty || self.payload_needs_barrier || self.publication.is_some())
            && unsafe { crate::hal::syscall_get_escape_active() } != 0;
        #[cfg(feature = "boot-smoke-tests")]
        if runtime_commit {
            assert!(crate::sync::interrupts_enabled(), "runtime DunitFS commit must allow IRQs");
        }
        self.commit()?;
        #[cfg(feature = "boot-smoke-tests")]
        if runtime_commit {
            use core::sync::atomic::{AtomicBool, Ordering};
            static REPORTED: AtomicBool = AtomicBool::new(false);
            if !REPORTED.swap(true, Ordering::Relaxed) {
                crate::serial_write("[VFS-IRQ] dirty DunitFS fsync completed with IF enabled\r\n");
            }
        }
        Ok(())
    }

    fn ftruncate_handle(&mut self, handle: FileHandle, len: u64) -> Result<()> {
        self.check_writable_access()?;
        let hidx = self.handle_index(handle).ok_or(VfsError::InvalidDescriptor)?;
        if !self.handles[hidx].1.flags.can_write() {
            return Err(VfsError::PermissionDenied);
        }
        let node = self.handles[hidx].1.node;
        if node == usize::MAX {
            return Err(VfsError::IsADirectory);
        }
        let meta = self
            .nodes
            .get(node)
            .and_then(Option::as_ref)
            .ok_or(VfsError::NotFound)?;
        if meta.file_type != FileType::File {
            return Err(VfsError::IsADirectory);
        }
        self.resize_node(node, len, self.handles[hidx].1.authority)
    }

    fn cache_identity(&mut self, handle: FileHandle) -> Option<u64> {
        let hidx = self.handle_index(handle)?;
        let node = self.handles[hidx].1.node;
        let meta = self.nodes.get_mut(node)?.as_mut()?;
        if meta.file_type != FileType::File {
            return None;
        }
        if meta.cache_id == 0 {
            meta.cache_id = fresh_cache_id();
        }
        Some(meta.cache_id)
    }

    fn readdir(&mut self, path: &str) -> Result<Vec<DirEntry>> {
        self.read_listing(Self::clean(path), self.geom.version == Version::V3)
    }

    fn readdir_into(&mut self, path: &str, entries: &mut [DirEntry]) -> Result<usize> {
        let strict_names = self.geom.version == Version::V3;
        let mut count = 0;
        for (entry, node) in entries.iter_mut().zip(self.listing(Self::clean(path))?) {
            *entry = directory_entry(node, strict_names)?;
            count += 1;
        }
        Ok(count)
    }

    fn create(&mut self, path: &str) -> Result<()> {
        self.create_node(path, FileType::File, WriteAuthority::Ambient).map(|_| ())
    }

    fn mkdir(&mut self, path: &str) -> Result<()> {
        self.create_node(path, FileType::Directory, WriteAuthority::Ambient).map(|_| ())
    }

    fn remove(&mut self, path: &str) -> Result<()> {
        self.remove_file_authorized(path, WriteAuthority::Ambient)
    }

    fn remove_dir(&mut self,path:&str)->Result<()> {
        self.remove_dir_authorized(path, WriteAuthority::Ambient)
    }

    fn rename(&mut self, old: &str, new: &str) -> Result<()> {
        self.rename_node(old, new, WriteAuthority::Ambient)
    }

    fn truncate(&mut self, path: &str) -> Result<()> {
        self.truncate_authorized(path, WriteAuthority::Ambient)
    }

    fn stat(&mut self, path: &str) -> Result<FileStat> {
        let clean = Self::clean(path);
        if clean.is_empty() {
            return Ok(FileStat {
                file_type: FileType::Directory,
                size: 0,
            });
        }
        let node = self.nodes[self.node_index(clean).ok_or(VfsError::NotFound)?]
            .as_ref()
            .unwrap();
        Ok(FileStat {
            file_type: node.file_type,
            size: node.size as usize,
        })
    }
}

/// First-fit: находит прогон свободных блоков в области данных, длиной не более
/// `max`. Возвращает `(start, len)` или `None`, если свободных блоков нет.
fn alloc_run(bitmap: &[u8], geom: &Geometry, max: u64) -> Option<(u64, u64)> {
    let mut block = geom.data_start;
    while block < geom.total_blocks {
        if !bit_get(bitmap, block) {
            let mut len = 1u64;
            while len < max
                && block + len < geom.total_blocks
                && !bit_get(bitmap, block + len)
            {
                len += 1;
            }
            return Some((block, len));
        }
        block += 1;
    }
    None
}

fn extent_run(extents: &[(u64, u64)], logical: u64) -> Option<(u64, u64)> {
    let mut acc = 0u64;
    for (start, len) in extents {
        if logical < acc + len {
            let offset = logical - acc;
            return Some((start + offset, len - offset));
        }
        acc += len;
    }
    None
}

fn validate_geometry(
    device: BlockDeviceInfo,
    partition_start: u64,
    partition_blocks: u64,
    geom: &Geometry,
) -> core::result::Result<(), DunitFsError> {
    validate_partition(device, partition_start, partition_blocks)?;
    if partition_blocks <= geom.data_start {
        return Err(DunitFsError::PartitionTooSmall);
    }
    Ok(())
}

fn validate_partition(
    device: BlockDeviceInfo,
    partition_start: u64,
    partition_blocks: u64,
) -> core::result::Result<(), DunitFsError> {
    if device.block_size != BLOCK_SIZE {
        return Err(DunitFsError::InvalidBlockSize);
    }
    if partition_blocks < FIRST_SLOT_START || partition_start
            .checked_add(partition_blocks)
            .map(|end| end > device.blocks)
            .unwrap_or(true)
    {
        return Err(DunitFsError::PartitionTooSmall);
    }
    Ok(())
}

fn read_partition_block(
    device: BlockDeviceInfo,
    start: u64,
    blocks: u64,
    relative: u64,
    data: &mut [u8; BLOCK_SIZE],
) -> core::result::Result<(), DunitFsError> {
    io::read_partition_blocks(device, start, blocks, relative, data)
}

fn write_partition_block(
    device: BlockDeviceInfo,
    start: u64,
    blocks: u64,
    relative: u64,
    data: &[u8; BLOCK_SIZE],
) -> core::result::Result<(), DunitFsError> {
    io::write_partition_blocks(device, start, blocks, relative, data)
}

fn fresh_cache_id() -> u64 {
    NEXT_DUNITFS_CACHE_ID.fetch_add(1, core::sync::atomic::Ordering::Relaxed)
}

fn owned_path(path: &str) -> Result<String> {
    let mut owned = String::new();
    owned.try_reserve_exact(path.len()).map_err(|_| VfsError::OutOfMemory)?;
    owned.push_str(path);
    Ok(owned)
}

fn child_path(parent: &str, leaf: &str) -> Result<String> {
    let mut path = String::new();
    let len = parent.len().checked_add(leaf.len()).and_then(|n| n.checked_add(usize::from(!parent.is_empty())))
        .filter(|&n| n <= PATH_SIZE).ok_or(VfsError::InvalidPath)?;
    path.try_reserve_exact(len).map_err(|_| VfsError::OutOfMemory)?;
    path.push_str(parent);
    if !parent.is_empty() {
        path.push('/');
    }
    path.push_str(leaf);
    Ok(path)
}

fn directory_entry(node: &Node, strict: bool) -> Result<DirEntry> {
    let name = basename(&node.path);
    if strict && name.len() > DirEntry::NAME_CAPACITY {
        return Err(VfsError::FileTooBig);
    }
    Ok(DirEntry::new(name, node.file_type))
}

fn descendant<'a>(parent: &str, path: &'a str) -> Option<&'a str> {
    path.strip_prefix(parent)?.strip_prefix('/')
}

fn is_direct_child(parent: &str, child: &str) -> bool {
    if parent.is_empty() {
        return !child.is_empty() && !child.contains('/');
    }
    descendant(parent, child)
        .map(|suffix| !suffix.is_empty() && !suffix.contains('/'))
        .unwrap_or(false)
}

fn basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}
