use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::clock;
use crate::drivers::block::{self, BlockDeviceInfo};
use crate::fs::vfs::{
    DirEntry, FileHandle, FileStat, FileSystem, FileType, OpenFlags, Result, VfsError,
    VirtualFileSystem,
};

#[path = "dunitfs_crc.rs"]
mod checksum;
use checksum::crc32;
#[path = "dunitfs_file.rs"]
mod file;
#[path = "dunitfs_io.rs"]
mod io;
#[path = "dunitfs_metadata.rs"]
mod metadata;
pub(crate) use metadata::PreparedFormat;
pub use metadata::{format, fsck, locate_dunit_partition, FsckVerdict};
#[cfg(feature = "boot-smoke-tests")]
use metadata::{read_slot, reserve_slot, write_slot};

// ====================================================================
// DunitFS v2 on-disk format
//
// Layout (all relative to the partition start, 512-byte blocks):
//   block 0            primary superblock
//   block 1            backup  superblock
//   slot 0             [allocation bitmap | node table]
//   slot 1             [allocation bitmap | node table]  (COW ping-pong)
//   data region        file extents
//
// Each superblock carries a monotonically increasing `generation` and the
// index of the metadata slot it describes, plus a CRC of that slot image.
// A commit writes the new metadata image to the *inactive* slot, then
// publishes a superblock (gen+1) that points at it. The confirmed superblock
// and its slot stay intact until publication in the other copy. With matching
// copies, the primary is updated first.
//
// Recovery (`load`): among the superblocks with a valid magic/version/CRC,
// pick the highest generation whose referenced slot still matches its
// recorded `slot_crc`. A torn slot write fails the CRC check and the loader
// falls back to an older valid generation.
//
// Data blocks are written in place and are NOT crash-atomic; only metadata
// (bitmap + node table + superblock) is. Uncommitted allocations revert on
// crash because the bitmap reverts with the rest of the metadata, so any
// orphaned data blocks are simply marked free again. `fsync`/`close` commit
// the deferred metadata; structural ops commit immediately.
// ====================================================================
const MAGIC: &[u8; 8] = b"DUNITFS2";
const VERSION: u32 = 2;
const BLOCK_SIZE: usize = 512;
const MAX_NODES: usize = 64;
const NODE_SIZE: usize = 256;
const PATH_SIZE: usize = 120;
const MAX_EXTENTS: usize = 6;
const NODE_TABLE_BLOCKS: u64 = (MAX_NODES * NODE_SIZE / BLOCK_SIZE) as u64; // 32
const PRIMARY_SB: u64 = 0;
const BACKUP_SB: u64 = 1;
const FIRST_SLOT_START: u64 = 2;
const DEFAULT_FILE_MODE: u16 = 0o644;
const DEFAULT_DIR_MODE: u16 = 0o755;
const SB_CRC_OFFSET: usize = 508;
const NODE_CRC_OFFSET: usize = 252;

/// Boot-published owned backend; VFS and open descriptions retain the same lock.
static MOUNTED_FS: crate::sync::OnceCell<alloc::sync::Arc<crate::sync::SpinLock<DunitFs>>> = crate::sync::OnceCell::new();

pub fn is_mounted() -> bool { MOUNTED_FS.get().is_some() }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DunitFsError {
    InvalidBlockSize,
    PartitionTooSmall,
    InvalidSuperblock,
    CorruptMetadata,
    InvalidAllocationBitmap,
    AlreadyMounted,
    OutOfMemory,
    Io,
    Vfs(VfsError),
}

impl DunitFsError {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InvalidBlockSize => "block size must be 512 bytes",
            Self::PartitionTooSmall => "partition is too small",
            Self::InvalidSuperblock => "invalid DunitFS superblock",
            Self::CorruptMetadata => "corrupt DunitFS metadata",
            Self::InvalidAllocationBitmap => "inconsistent DunitFS allocation bitmap",
            Self::AlreadyMounted => "DunitFS is already mounted",
            Self::OutOfMemory => "insufficient memory for DunitFS metadata",
            Self::Io => "block I/O error",
            Self::Vfs(_) => "VFS mount error",
        }
    }
}

/// Геометрия раздела: вычисляется из его размера, одна и та же в Rust и в
/// `tools/install_disk.py` (единый источник истины формата).
#[derive(Clone, Copy)]
struct Geometry {
    total_blocks: u64,
    bitmap_blocks: u64,
    slot_blocks: u64,
    slot0_start: u64,
    slot1_start: u64,
    data_start: u64,
}

impl Geometry {
    fn derive(total_blocks: u64) -> Self {
        let bitmap_bytes = total_blocks.div_ceil(8);
        let bitmap_blocks = bitmap_bytes.div_ceil(BLOCK_SIZE as u64);
        let slot_blocks = bitmap_blocks + NODE_TABLE_BLOCKS;
        let slot0_start = FIRST_SLOT_START;
        let slot1_start = slot0_start + slot_blocks;
        let data_start = slot1_start + slot_blocks;
        Self {
            total_blocks,
            bitmap_blocks,
            slot_blocks,
            slot0_start,
            slot1_start,
            data_start,
        }
    }

    fn bitmap_len(&self) -> usize {
        (self.bitmap_blocks * BLOCK_SIZE as u64) as usize
    }

    fn slot_bytes(&self) -> usize {
        (self.slot_blocks * BLOCK_SIZE as u64) as usize
    }

    fn slot_start(&self, slot: u32) -> u64 {
        if slot == 0 {
            self.slot0_start
        } else {
            self.slot1_start
        }
    }
}
/// Разобранный суперблок. CRC и magic проверены при чтении.
#[derive(Clone, Copy)]
struct SuperBlock {
    generation: u64,
    active_slot: u32,
    slot_crc: u32,
    geom: Geometry,
}

impl SuperBlock {
    fn encode(&self, block: &mut [u8; BLOCK_SIZE]) {
        block.fill(0);
        block[..8].copy_from_slice(MAGIC);
        put_u32(block, 8, VERSION);
        put_u32(block, 12, BLOCK_SIZE as u32);
        put_u64(block, 16, self.geom.total_blocks);
        put_u64(block, 24, self.generation);
        put_u32(block, 32, self.active_slot);
        put_u32(block, 36, MAX_NODES as u32);
        put_u32(block, 40, NODE_SIZE as u32);
        put_u32(block, 44, self.geom.bitmap_blocks as u32);
        put_u32(block, 48, self.geom.slot_blocks as u32);
        put_u32(block, 52, MAX_EXTENTS as u32);
        put_u32(block, 56, PATH_SIZE as u32);
        put_u64(block, 64, self.geom.slot0_start);
        put_u64(block, 72, self.geom.slot1_start);
        put_u64(block, 80, self.geom.data_start);
        put_u32(block, 88, self.slot_crc);
        let checksum = crc32(&block[..SB_CRC_OFFSET]);
        put_u32(block, SB_CRC_OFFSET, checksum);
    }

    /// Декодирует суперблок и сверяет его с ожидаемой геометрией раздела.
    /// Любое несовпадение magic/version/геометрии/CRC → `None`.
    fn decode(block: &[u8; BLOCK_SIZE], expected: &Geometry) -> Option<Self> {
        if &block[..8] != MAGIC
            || get_u32(block, 8) != VERSION
            || get_u32(block, 12) != BLOCK_SIZE as u32
            || get_u64(block, 16) != expected.total_blocks
            || get_u32(block, 36) != MAX_NODES as u32
            || get_u32(block, 40) != NODE_SIZE as u32
            || get_u32(block, 44) != expected.bitmap_blocks as u32
            || get_u32(block, 48) != expected.slot_blocks as u32
            || get_u32(block, 52) != MAX_EXTENTS as u32
            || get_u32(block, 56) != PATH_SIZE as u32
            || get_u64(block, 64) != expected.slot0_start
            || get_u64(block, 72) != expected.slot1_start
            || get_u64(block, 80) != expected.data_start
            || get_u32(block, SB_CRC_OFFSET) != crc32(&block[..SB_CRC_OFFSET])
        {
            return None;
        }
        let active_slot = get_u32(block, 32);
        if active_slot > 1 {
            return None;
        }
        Some(Self {
            generation: get_u64(block, 24),
            active_slot,
            slot_crc: get_u32(block, 88),
            geom: *expected,
        })
    }
}

#[derive(Clone)]
struct Node {
    path: String,
    file_type: FileType,
    mode: u16,
    size: u64,
    ctime_ns: u64,
    mtime_ns: u64,
    extents: [(u64, u64); MAX_EXTENTS],
    extent_count: usize,
}

impl Node {
    fn allocated_blocks(&self) -> u64 {
        self.extents[..self.extent_count]
            .iter()
            .map(|(_, len)| *len)
            .sum()
    }
}

struct OpenHandle {
    node: usize,
    offset: usize,
    flags: OpenFlags,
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
    nodes: [Option<Node>; MAX_NODES],
    handles: Vec<(FileHandle, OpenHandle)>,
    next_handle: FileHandle,
    dirty: bool,
    /// Деградированный монтаж (fsck/recovery, M5 item 5): слот физически цел, но
    /// часть узлов отброшена как битые. Любая мутация запрещена — ФС read-only.
    read_only: bool,
    cache_ids: [u64; MAX_NODES],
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
    let fs = alloc::sync::Arc::new(crate::sync::SpinLock::new(
        DunitFs::load(device, partition_start, partition_blocks)?));
    vfs.mount(path, fs.clone()).map_err(DunitFsError::Vfs)?;
    MOUNTED_FS.set(fs).map_err(|_| DunitFsError::AlreadyMounted)?;
    Ok(())
}

/// Opt-in archive-to-disk handoff. GPT selects topology and DunitFS CRCs
/// check storage consistency; neither grants execution privilege or verifies
/// program bytes. Bootstrap services still resolve directly from the archive.
pub(crate) fn activate_installed(
    selected: crate::storage::boot_disk::SystemPartition,
) -> core::result::Result<(), &'static str> {
    use alloc::sync::Arc;
    use crate::sync::SpinLock;

    let data = selected.data.map_err(|error| error.reason())?;
    if selected.device.readonly {
        return Err("data-read-only-device");
    }
    let mut system = DunitFs::load(selected.device, selected.partition.first_lba, selected.partition.blocks())
        .map_err(|error| match error {
            DunitFsError::OutOfMemory => "system-metadata-memory",
            _ => "system-filesystem",
        })?;
    if system.read_only {
        return Err("system-degraded");
    }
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
    system.read_only = true;

    let data_fs = DunitFs::load_installed_data(selected.device, data.first_lba, data.blocks())
        .map_err(|error| match error {
            DunitFsError::OutOfMemory => "data-metadata-memory",
            DunitFsError::CorruptMetadata => "data-degraded",
            DunitFsError::InvalidAllocationBitmap => "data-allocation",
            _ => "data-filesystem",
        })?;
    let mut vfs = crate::fs::vfs::get_vfs().ok_or("vfs-unavailable")?;
    if MOUNTED_FS.get().is_some() {
        return Err("vfs-already-mounted");
    }
    let data_fs = Arc::try_new(SpinLock::new(data_fs)).map_err(|_| "data-backend-memory")?;
    let system = Arc::try_new(SpinLock::new(system)).map_err(|_| "system-backend-memory")?;
    vfs.publish_installed_root(system, data_fs.clone()).map_err(|_| "vfs-layout")?;
    // Called before APs/userspace, with the VFS lock held. With no other
    // publisher the checked empty cell must accept the live Data backend.
    if MOUNTED_FS.set(data_fs).is_err() {
        unreachable!("installed root has a concurrent publisher");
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
    fn capability_path(&self,handle:FileHandle)->Result<String> {
        let index=self.handle_index(handle).ok_or(VfsError::InvalidDescriptor)?;
        let node=self.handles[index].1.node;
        if node==usize::MAX{return Ok(String::new());}
        self.nodes[node].as_ref().map(|n|n.path.clone()).ok_or(VfsError::NotFound)
    }
    /// Запрещает любую мутацию на деградированном (read-only) монтаже. Так
    /// отброшенные при деградации узлы не вытесняются с диска случайной записью.
    fn ensure_writable(&self) -> Result<()> {
        if self.read_only {
            return Err(VfsError::PermissionDenied);
        }
        Ok(())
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

    fn create_node(&mut self, path: &str, file_type: FileType) -> Result<()> {
        self.ensure_writable()?;
        let clean = Self::clean(path);
        if clean.is_empty() || clean.len() > PATH_SIZE || !self.parent_exists(clean) {
            return Err(VfsError::InvalidPath);
        }
        if self.node_index(clean).is_some() {
            return Err(VfsError::AlreadyExists);
        }
        let index = self.free_node_index().ok_or(VfsError::IoError)?;
        let now = clock::monotonic_ns();
        let mode = if file_type == FileType::Directory {
            DEFAULT_DIR_MODE
        } else {
            DEFAULT_FILE_MODE
        };
        self.nodes[index] = Some(Node {
            path: String::from(clean),
            file_type,
            mode,
            size: 0,
            ctime_ns: now,
            mtime_ns: now,
            extents: [(0, 0); MAX_EXTENTS],
            extent_count: 0,
        });
        self.cache_ids[index] = NEXT_DUNITFS_CACHE_ID.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
        self.dirty = true;
        self.commit()
    }

    /// Переименование. Для каталога переписывает пути всех потомков (prefix
    /// `old/` → `new/`), предварительно проверив, что новые пути укладываются в
    /// `PATH_SIZE`. Фиксируется немедленно (структурная операция).
    fn rename_node(&mut self, old: &str, new: &str) -> Result<()> {
        self.ensure_writable()?;
        let old_clean = Self::clean(old);
        let new_clean = Self::clean(new);
        let index = self.node_index(old_clean).ok_or(VfsError::NotFound)?;
        if new_clean.is_empty() || new_clean.len() > PATH_SIZE {
            return Err(VfsError::InvalidPath);
        }
        if self.node_index(new_clean).is_some() {
            return Err(VfsError::AlreadyExists);
        }
        if !self.parent_exists(new_clean) {
            return Err(VfsError::InvalidPath);
        }
        let is_dir = self.nodes[index].as_ref().unwrap().file_type == FileType::Directory;
        if is_dir {
            let prefix = format!("{}/", old_clean);
            let mut rewrites: Vec<(usize, String)> = Vec::new();
            for (child_index, entry) in self.nodes.iter().enumerate() {
                let Some(node) = entry else {
                    continue;
                };
                if let Some(suffix) = node.path.strip_prefix(&prefix) {
                    let new_child = format!("{}/{}", new_clean, suffix);
                    if new_child.len() > PATH_SIZE {
                        return Err(VfsError::InvalidPath);
                    }
                    rewrites.push((child_index, new_child));
                }
            }
            for (child_index, new_child) in rewrites {
                self.nodes[child_index].as_mut().unwrap().path = new_child;
            }
        }
        let now = clock::monotonic_ns();
        let node = self.nodes[index].as_mut().unwrap();
        node.path = String::from(new_clean);
        node.mtime_ns = now;
        self.dirty = true;
        self.commit()
    }
}

impl FileSystem for DunitFs {
    fn cap_relation(&mut self,source:FileHandle,destination:FileHandle)->Result<dunit_file_cap_abi::Relation>{
        let source=self.capability_path(source)?;let destination=self.capability_path(destination)?;
        Ok(dunit_file_cap_abi::Relation::paths(&source,&destination))
    }
    fn cap_open(&mut self, path: &str, flags: OpenFlags) -> Result<FileHandle> {
        if flags.can_write() || flags.create() || flags.trunc() {
            self.ensure_writable()?;
        }
        let clean=Self::clean(path);
        let node=if clean.is_empty() {usize::MAX} else {self.node_index(clean).ok_or(VfsError::NotFound)?};
        let handle=self.next_handle;self.next_handle+=1;
        self.handles.push((handle,OpenHandle{node,offset:0,flags}));
        Ok(handle)
    }
    fn cap_child(&mut self, parent: FileHandle, path: &str, flags: OpenFlags) -> Result<FileHandle> {
        if !super::file_cap::relative(path) {return Err(VfsError::InvalidPath);}
        let mut base=self.capability_path(parent)?;
        if self.stat_handle(parent)?.file_type!=FileType::Directory {return Err(VfsError::NotADirectory);}
        if !base.is_empty(){base.push('/');}base.push_str(path);
        self.cap_open(&base,flags)
    }
    fn cap_readdir(&mut self, handle: FileHandle) -> Result<Vec<DirEntry>> {
        let path=self.capability_path(handle)?;
        if self.stat_handle(handle)?.file_type!=FileType::Directory {return Err(VfsError::NotADirectory);}
        let mut result=Vec::new();
        for node in self.nodes.iter().flatten() {
            if is_direct_child(&path,&node.path) {
                let name=basename(&node.path);
                if name.len()>64 {return Err(VfsError::FileTooBig);}
                result.push(DirEntry::new(name,node.file_type));
            }
        }
        Ok(result)
    }
    fn cap_remove(&mut self, handle: FileHandle) -> Result<()> {
        let i=self.handle_index(handle).ok_or(VfsError::InvalidDescriptor)?;
        if !self.handles[i].1.flags.can_write(){return Err(VfsError::PermissionDenied);}
        let path=self.capability_path(handle)?;
        if path.is_empty(){return Err(VfsError::PermissionDenied);}
        match self.stat_handle(handle)?.file_type {
            FileType::File=>self.remove(&path),
            FileType::Directory=>self.remove_dir(&path),
            FileType::Device=>Err(VfsError::Unsupported),
        }
    }
    fn cap_move_to(&mut self, source:FileHandle,destination:FileHandle,leaf:&str)->Result<()> {
        if !super::file_cap::relative(leaf)||leaf.contains('/'){return Err(VfsError::InvalidPath);}
        for h in [source,destination] {
            let i=self.handle_index(h).ok_or(VfsError::InvalidDescriptor)?;
            if !self.handles[i].1.flags.can_write(){return Err(VfsError::PermissionDenied);}
        }
        let old=self.capability_path(source)?;
        if old.is_empty(){return Err(VfsError::PermissionDenied);}
        let mut new=self.capability_path(destination)?;
        if self.stat_handle(destination)?.file_type!=FileType::Directory{return Err(VfsError::NotADirectory);}
        if !new.is_empty(){new.push('/');}new.push_str(leaf);
        let prefix=alloc::format!("{old}/");
        if new.starts_with(&prefix){return Err(VfsError::InvalidPath);}
        self.rename_node(&old,&new)
    }
    fn cap_create_child(&mut self,parent:FileHandle,leaf:&str,kind:FileType,flags:OpenFlags)->Result<FileHandle> {
        if !super::file_cap::relative(leaf)||leaf.contains('/'){return Err(VfsError::InvalidPath);}
        let i=self.handle_index(parent).ok_or(VfsError::InvalidDescriptor)?;
        if !self.handles[i].1.flags.can_write(){return Err(VfsError::PermissionDenied);}
        if self.stat_handle(parent)?.file_type!=FileType::Directory{return Err(VfsError::NotADirectory);}
        let mut path=self.capability_path(parent)?;
        if !path.is_empty(){path.push('/');}path.push_str(leaf);
        match kind {FileType::File=>self.create(&path)?,FileType::Directory=>self.mkdir(&path)?,FileType::Device=>return Err(VfsError::Unsupported)}
        self.cap_open(&path,flags)
    }
    fn open(&mut self, path: &str, flags: OpenFlags) -> Result<FileHandle> {
        if !flags.is_valid() {
            return Err(VfsError::PermissionDenied);
        }
        if flags.can_write() || flags.create() || flags.trunc() {
            self.ensure_writable()?;
        }
        let clean = Self::clean(path);
        // O_EXCL: exclusive create must fail if the path already exists.
        if flags.create() && flags.is_exclusive() && self.node_index(clean).is_some() {
            return Err(VfsError::AlreadyExists);
        }
        let index = match self.node_index(clean) {
            Some(index) => index,
            None if flags.create() => {
                self.create(clean)?;
                self.node_index(clean).ok_or(VfsError::IoError)?
            }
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
        let handle = self.next_handle;
        self.next_handle += 1;
        self.handles
            .push((handle, OpenHandle { node: index, offset, flags }));
        Ok(handle)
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
        let offset = if self.handles[handle_index].1.flags.append() {
            size
        } else {
            self.handles[handle_index].1.offset
        };
        let written = self.write_node(node, offset, buf)?;
        self.handles[handle_index].1.offset = offset + written;
        Ok(written)
    }

    fn close(&mut self, handle: FileHandle) -> Result<()> {
        let index = self.handle_index(handle).ok_or(VfsError::InvalidDescriptor)?;
        self.handles.remove(index);
        // Фиксируем отложенные метаданные (размер/экстенты), если они менялись.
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
        let runtime_commit = self.dirty && unsafe { crate::hal::syscall_get_escape_active() } != 0;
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
        self.ensure_writable()?;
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
        self.resize_node(node, len)
    }

    fn cache_identity(&mut self, handle: FileHandle) -> Option<u64> {
        let hidx = self.handle_index(handle)?;
        let node = self.handles[hidx].1.node;
        if node >= MAX_NODES {
            return None;
        }
        let meta = self.nodes[node].as_ref()?;
        if meta.file_type != FileType::File {
            return None;
        }
        if self.cache_ids[node] == 0 {
            self.cache_ids[node] =
                NEXT_DUNITFS_CACHE_ID.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
        }
        Some(self.cache_ids[node])
    }

    fn readdir(&mut self, path: &str) -> Result<Vec<DirEntry>> {
        let mut buffer = [DirEntry::empty(); 64];
        let count = self.readdir_into(path, &mut buffer)?;
        Ok(buffer[..count].to_vec())
    }

    fn readdir_into(&mut self, path: &str, entries: &mut [DirEntry]) -> Result<usize> {
        let clean = Self::clean(path);
        if !clean.is_empty() {
            let index = self.node_index(clean).ok_or(VfsError::NotFound)?;
            if self.nodes[index].as_ref().unwrap().file_type != FileType::Directory {
                return Err(VfsError::NotADirectory);
            }
        }
        let mut count = 0usize;
        for node in self.nodes.iter().flatten() {
            if is_direct_child(clean, &node.path) && count < entries.len() {
                entries[count] = DirEntry::new(basename(&node.path), node.file_type);
                count += 1;
            }
        }
        Ok(count)
    }

    fn create(&mut self, path: &str) -> Result<()> {
        self.create_node(path, FileType::File)
    }

    fn mkdir(&mut self, path: &str) -> Result<()> {
        self.create_node(path, FileType::Directory)
    }

    fn remove(&mut self, path: &str) -> Result<()> {
        self.ensure_writable()?;
        let clean = Self::clean(path);
        let index = self.node_index(clean).ok_or(VfsError::NotFound)?;
        if self.nodes[index].as_ref().unwrap().file_type != FileType::File {
            return Err(VfsError::IsADirectory);
        }
        self.trim_extents(index, 0);
        self.nodes[index] = None;
        self.handles.retain(|entry| entry.1.node != index);
        self.dirty = true;
        self.commit()
    }

    fn remove_dir(&mut self,path:&str)->Result<()> {
        self.ensure_writable()?;
        let clean=Self::clean(path);
        if clean.is_empty(){return Err(VfsError::PermissionDenied);}
        let index=self.node_index(clean).ok_or(VfsError::NotFound)?;
        if self.nodes[index].as_ref().unwrap().file_type!=FileType::Directory {return Err(VfsError::NotADirectory);}
        let prefix=alloc::format!("{clean}/");
        if self.nodes.iter().flatten().any(|n|n.path.starts_with(&prefix)){return Err(VfsError::DirectoryNotEmpty);}
        self.nodes[index]=None;
        self.handles.retain(|entry|entry.1.node!=index);
        self.dirty=true;self.commit()
    }

    fn rename(&mut self, old: &str, new: &str) -> Result<()> {
        self.rename_node(old, new)
    }

    fn truncate(&mut self, path: &str) -> Result<()> {
        self.ensure_writable()?;
        let clean = Self::clean(path);
        let index = self.node_index(clean).ok_or(VfsError::NotFound)?;
        if self.nodes[index].as_ref().unwrap().file_type != FileType::File {
            return Err(VfsError::IsADirectory);
        }
        self.trim_extents(index, 0);
        let node = self.nodes[index].as_mut().unwrap();
        node.size = 0;
        node.mtime_ns = clock::monotonic_ns();
        self.cache_ids[index] = NEXT_DUNITFS_CACHE_ID.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
        self.dirty = true;
        self.commit()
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

/// Сериализует узел в 256-байтовую запись (включая CRC в `[252..256)`).
fn encode_node(entry: &mut [u8], node: &Node) {
    entry.fill(0);
    entry[0] = 1;
    entry[1] = match node.file_type {
        FileType::File => 1,
        FileType::Directory => 2,
        FileType::Device => 1,
    };
    put_u16(entry, 2, node.mode);
    entry[4] = node.extent_count as u8;
    put_u64(entry, 8, node.size);
    put_u64(entry, 16, node.ctime_ns);
    put_u64(entry, 24, node.mtime_ns);
    for (i, (start, len)) in node.extents.iter().enumerate() {
        put_u64(entry, 32 + i * 16, *start);
        put_u64(entry, 40 + i * 16, *len);
    }
    put_u16(entry, 128, node.path.len() as u16);
    entry[132..132 + node.path.len()].copy_from_slice(node.path.as_bytes());
    let checksum = crc32(&entry[..NODE_CRC_OFFSET]);
    put_u32(entry, NODE_CRC_OFFSET, checksum);
}

/// Разбирает 256-байтовую запись узла. CRC уже проверен вызывающей стороной.
fn decode_node(entry: &[u8], geom: &Geometry) -> core::result::Result<Node, DunitFsError> {
    let file_type = match entry[1] {
        1 => FileType::File,
        2 => FileType::Directory,
        _ => return Err(DunitFsError::CorruptMetadata),
    };
    let extent_count = entry[4] as usize;
    if extent_count > MAX_EXTENTS {
        return Err(DunitFsError::CorruptMetadata);
    }
    let size = get_u64(entry, 8);
    let mut extents = [(0u64, 0u64); MAX_EXTENTS];
    for (i, slot) in extents.iter_mut().enumerate() {
        let start = get_u64(entry, 32 + i * 16);
        let len = get_u64(entry, 40 + i * 16);
        *slot = (start, len);
        if i < extent_count {
            if len == 0
                || start < geom.data_start
                || start.checked_add(len).is_none()
                || start + len > geom.total_blocks
            {
                return Err(DunitFsError::CorruptMetadata);
            }
        } else if start != 0 || len != 0 {
            return Err(DunitFsError::CorruptMetadata);
        }
    }
    let allocated: u64 = extents[..extent_count].iter().map(|(_, l)| *l).sum();
    let path_len = get_u16(entry, 128) as usize;
    if path_len == 0 || path_len > PATH_SIZE {
        return Err(DunitFsError::CorruptMetadata);
    }
    let path = core::str::from_utf8(&entry[132..132 + path_len])
        .map_err(|_| DunitFsError::CorruptMetadata)?;
    if file_type == FileType::Directory && (size != 0 || extent_count != 0) {
        return Err(DunitFsError::CorruptMetadata);
    }
    if size > allocated.saturating_mul(BLOCK_SIZE as u64) {
        return Err(DunitFsError::CorruptMetadata);
    }
    let mut node_path = String::new();
    node_path.try_reserve_exact(path_len).map_err(|_| DunitFsError::OutOfMemory)?;
    node_path.push_str(path);
    Ok(Node {
        path: node_path,
        file_type,
        mode: get_u16(entry, 2),
        size,
        ctime_ns: get_u64(entry, 16),
        mtime_ns: get_u64(entry, 24),
        extents,
        extent_count,
    })
}

// --- allocation bitmap (1 бит на блок раздела, LSB-first) -----------
fn bit_get(bitmap: &[u8], index: u64) -> bool {
    let byte = (index / 8) as usize;
    byte < bitmap.len() && (bitmap[byte] >> (index % 8)) & 1 == 1
}

fn bit_set(bitmap: &mut [u8], index: u64) {
    let byte = (index / 8) as usize;
    if byte < bitmap.len() {
        bitmap[byte] |= 1 << (index % 8);
    }
}

fn bit_clear(bitmap: &mut [u8], index: u64) {
    let byte = (index / 8) as usize;
    if byte < bitmap.len() {
        bitmap[byte] &= !(1 << (index % 8));
    }
}

fn mark_used(bitmap: &mut [u8], start: u64, len: u64) {
    for block in start..start + len {
        bit_set(bitmap, block);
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
    if device.block_size != BLOCK_SIZE {
        return Err(DunitFsError::InvalidBlockSize);
    }
    if partition_blocks <= geom.data_start
        || partition_start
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

fn extents_overlap(left: &Node, right: &Node) -> bool {
    for (lstart, llen) in &left.extents[..left.extent_count] {
        for (rstart, rlen) in &right.extents[..right.extent_count] {
            if lstart < &(rstart + rlen) && rstart < &(lstart + llen) {
                return true;
            }
        }
    }
    false
}

fn is_direct_child(parent: &str, child: &str) -> bool {
    if parent.is_empty() {
        return !child.is_empty() && !child.contains('/');
    }
    child
        .strip_prefix(parent)
        .and_then(|suffix| suffix.strip_prefix('/'))
        .map(|suffix| !suffix.is_empty() && !suffix.contains('/'))
        .unwrap_or(false)
}

fn basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn get_u16(data: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes(data[offset..offset + 2].try_into().unwrap())
}

fn get_u32(data: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(data[offset..offset + 4].try_into().unwrap())
}

fn get_u64(data: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(data[offset..offset + 8].try_into().unwrap())
}

fn put_u16(data: &mut [u8], offset: usize, value: u16) {
    data[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
}

fn put_u32(data: &mut [u8], offset: usize, value: u32) {
    data[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn put_u64(data: &mut [u8], offset: usize, value: u64) {
    data[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
}

// ====================================================================
// Boot smoke self-test (feature `boot-smoke-tests`): проверяет оба
// acceptance-критерия item 4 — (1) create/write/fsync/reboot/read и
// (2) восстановление после прерванного обновления метаданных. Запускается
// из drivers::init ПЕРЕД auto_mount на отдельном экземпляре ФС, который
// полностью отбрасывается до монтирования /persist (нет двух писателей).
// Деструктивный тест и переформатирование выполняются только на первой
// загрузке (sentinel отсутствует), чтобы persist переживал перезагрузку
// при повторном использовании того же диска.
// ====================================================================
#[cfg(feature = "boot-smoke-tests")]
const SMOKE_PAYLOAD: &str = "DUNIT-PERSIST-V2";
#[cfg(feature = "boot-smoke-tests")]
const SMOKE_SENTINEL: &str = "smoke_persist";

#[cfg(feature = "boot-smoke-tests")]
fn smoke_write_flags() -> OpenFlags {
    OpenFlags::from_bits(
        OpenFlags::READ.bits()
            | OpenFlags::WRITE.bits()
            | OpenFlags::CREATE.bits()
            | OpenFlags::TRUNC.bits(),
    )
}

#[cfg(feature = "boot-smoke-tests")]
fn smoke_append_flags() -> OpenFlags {
    OpenFlags::from_bits(OpenFlags::WRITE.bits() | OpenFlags::APPEND.bits())
}

#[cfg(feature = "boot-smoke-tests")]
fn write_whole(fs: &mut DunitFs, path: &str, data: &[u8]) -> Result<()> {
    let handle = fs.open(path, smoke_write_flags())?;
    fs.write(handle, data)?;
    fs.close(handle)?; // close → commit
    Ok(())
}

#[cfg(feature = "boot-smoke-tests")]
fn read_whole(fs: &mut DunitFs, path: &str) -> Result<String> {
    let handle = fs.open(path, OpenFlags::READ)?;
    let mut out: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 128];
    loop {
        let read = fs.read(handle, &mut chunk)?;
        if read == 0 {
            break;
        }
        out.extend_from_slice(&chunk[..read]);
    }
    fs.close(handle)?;
    String::from_utf8(out).map_err(|_| VfsError::IoError)
}

#[cfg(feature = "boot-smoke-tests")]
impl DunitFs {
    /// Симулирует прерванный коммит метаданных: сериализует отложенный образ и
    /// его CRC как настоящий `commit`, пишет его в НЕактивный слот, но затем
    /// портит ПОСЛЕДНИЙ блок слота (как при потере питания на последнем секторе
    /// записи слота). После этого публикует валидный primary-суперблок (gen+1),
    /// объявляющий CRC ЦЕЛОГО образа; backup остаётся на прошлом поколении.
    /// Экземпляр затем отбрасывается без `commit` (у `DunitFs` нет `Drop`),
    /// поэтому на диске: разорванный primary + целый backup. Загрузчик обязан
    /// отвергнуть primary по несовпадению CRC и восстановить прошлое поколение
    /// из backup. Порча последнего блока гарантирует несовпадение CRC
    /// независимо от геометрии и прежнего содержимого слота.
    fn commit_torn_for_test(&mut self) -> Result<()> {
        self.refresh_node_table();
        let slot_crc = crc32(&self.slot_image);
        let inactive = 1 - self.active_slot;
        write_slot(
            self.device,
            self.partition_start,
            &self.geom,
            inactive,
            &self.slot_image,
        )
        .map_err(|_| VfsError::IoError)?;

        // Прерываем запись на последнем секторе слота: инвертируем его байты,
        // так что содержимое слота на диске заведомо отличается от CRC, который
        // объявит суперблок.
        let last = self.geom.slot_blocks - 1;
        let offset = (last * BLOCK_SIZE as u64) as usize;
        let mut torn = [0u8; BLOCK_SIZE];
        for (dst, src) in torn.iter_mut().zip(&self.slot_image[offset..offset + BLOCK_SIZE]) {
            *dst = !*src;
        }
        self.write_raw(self.geom.slot_start(inactive) + last, &torn)?;

        let sb = SuperBlock {
            generation: self.generation + 1,
            active_slot: inactive,
            slot_crc,
            geom: self.geom,
        };
        let mut block = [0u8; BLOCK_SIZE];
        sb.encode(&mut block);
        self.write_raw(PRIMARY_SB, &block)?;
        Ok(())
    }
}
#[cfg(feature = "boot-smoke-tests")]
fn run_recovery_test(device: BlockDeviceInfo, start: u64, blocks: u64) {
    if format(device, start, blocks).is_err() {
        crate::serial_write("[DUNITFS-V2] recovery format FAIL\r\n");
        return;
    }
    crate::serial_write("[DUNITFS-V2] format ok\r\n");

    let gen_before;
    {
        let Ok(mut fs) = DunitFs::load(device, start, blocks) else {
            crate::serial_write("[DUNITFS-V2] recovery load FAIL\r\n");
            return;
        };
        if write_whole(&mut fs, "keep", b"durable-A").is_err() {
            crate::serial_write("[DUNITFS-V2] recovery seed FAIL\r\n");
            return;
        }
        gen_before = fs.generation;
        // Отложенное изменение метаданных: дописываем в "keep" данные, выделяя
        // новый блок (size/extents/bitmap/mtime становятся dirty), и рвём коммит,
        // НЕ закрывая файл (close иначе зафиксировал бы метаданные).
        let staged = fs
            .open("keep", smoke_append_flags())
            .and_then(|handle| fs.write(handle, &[0x42u8; 600]).map(|_| ()))
            .and_then(|_| fs.commit_torn_for_test());
        if staged.is_err() {
            crate::serial_write("[DUNITFS-V2] recovery torn-stage FAIL\r\n");
            return;
        }
        // fs отбрасывается без commit → разорванный primary + целый backup.
    }

    match DunitFs::load(device, start, blocks) {
        Ok(mut fs) => {
            let recovered = fs.generation;
            let content = read_whole(&mut fs, "keep").unwrap_or_default();
            if recovered == gen_before && content == "durable-A" {
                crate::serial_write(&format!(
                    "[DUNITFS-V2] torn-commit recovered gen={} content={}\r\n",
                    recovered, content
                ));
            } else {
                crate::serial_write(&format!(
                    "[DUNITFS-V2] torn-commit recovery FAIL gen={} expected={} content={}\r\n",
                    recovered, gen_before, content
                ));
            }
        }
        Err(_) => crate::serial_write("[DUNITFS-V2] torn-commit recovery load FAIL\r\n"),
    }
}
/// Портит запись узла на диске так, чтобы воспроизвести DEGRADED, а не
/// Unrecoverable: ломает self-CRC целевого узла, но ПЕРЕСЧИТЫВАЕТ slot_crc под
/// порчу и переиздаёт оба суперблока (то же поколение/слот). Итог: slot-CRC
/// проходит (слот физически цел) ⇒ строгий `from_slot` падает на self-CRC узла
/// ⇒ `load()` поднимает read-only degraded mount, отбросив только битый узел.
#[cfg(feature = "boot-smoke-tests")]
fn corrupt_node_on_disk(
    device: BlockDeviceInfo,
    start: u64,
    blocks: u64,
    node_index: usize,
) -> Result<()> {
    let geom = Geometry::derive(blocks);
    let mut block = [0u8; BLOCK_SIZE];
    read_partition_block(device, start, blocks, PRIMARY_SB, &mut block)
        .map_err(|_| VfsError::IoError)?;
    let sb = SuperBlock::decode(&block, &geom).ok_or(VfsError::IoError)?;
    let mut slot_image = Vec::new();
    reserve_slot(&mut slot_image, &geom).map_err(|_| VfsError::IoError)?;
    read_slot(device, start, &geom, sb.active_slot, &mut slot_image)
        .map_err(|_| VfsError::IoError)?;

    // Байт внутри записи узла (в crc-покрытой области [..252]) → ломаем self-CRC.
    let byte = geom.bitmap_len() + node_index * NODE_SIZE + 140;
    slot_image[byte] ^= 0xff;
    write_slot(device, start, &geom, sb.active_slot, &slot_image)
        .map_err(|_| VfsError::IoError)?;

    let new_sb = SuperBlock {
        generation: sb.generation,
        active_slot: sb.active_slot,
        slot_crc: crc32(&slot_image),
        geom,
    };
    let mut sb_block = [0u8; BLOCK_SIZE];
    new_sb.encode(&mut sb_block);
    write_partition_block(device, start, blocks, PRIMARY_SB, &sb_block)
        .map_err(|_| VfsError::IoError)?;
    write_partition_block(device, start, blocks, BACKUP_SB, &sb_block)
        .map_err(|_| VfsError::IoError)?;
    Ok(())
}
/// Деструктивный тест item 5: формат → два файла → fsck ждёт Clean → порча узла
/// "bad" → fsck ждёт Degraded → load() даёт read-only degraded mount, уцелевший
/// "good" читается, битый "bad" отброшен, запись отклонена. Маркеры [FSCK-TEST].
#[cfg(feature = "boot-smoke-tests")]
fn run_fsck_test(device: BlockDeviceInfo, start: u64, blocks: u64) {
    if format(device, start, blocks).is_err() {
        crate::serial_write("[FSCK-TEST] format FAIL\r\n");
        return;
    }
    {
        let Ok(mut fs) = DunitFs::load(device, start, blocks) else {
            crate::serial_write("[FSCK-TEST] seed load FAIL\r\n");
            return;
        };
        if write_whole(&mut fs, "good", b"hello").is_err()
            || write_whole(&mut fs, "bad", b"corruptme").is_err()
        {
            crate::serial_write("[FSCK-TEST] seed FAIL\r\n");
            return;
        }
    }

    let bad_index = {
        let Ok(fs) = DunitFs::load(device, start, blocks) else {
            crate::serial_write("[FSCK-TEST] index load FAIL\r\n");
            return;
        };
        match fs.node_index("bad") {
            Some(i) => i,
            None => {
                crate::serial_write("[FSCK-TEST] seed FAIL\r\n");
                return;
            }
        }
    };

    // (1) до порчи — Clean.
    let Ok(clean) = fsck(device, start, blocks) else {
        crate::serial_write("[FSCK-TEST] clean verdict FAIL\r\n");
        return;
    };
    clean.emit();
    if clean.verdict == FsckVerdict::Clean {
        crate::serial_write("[FSCK-TEST] clean verdict ok\r\n");
    } else {
        crate::serial_write("[FSCK-TEST] clean verdict FAIL\r\n");
        return;
    }

    if corrupt_node_on_disk(device, start, blocks, bad_index).is_err() {
        crate::serial_write("[FSCK-TEST] corrupt FAIL\r\n");
        return;
    }

    // (2) после порчи — Degraded, ≥1 битый узел.
    let Ok(degraded) = fsck(device, start, blocks) else {
        crate::serial_write("[FSCK-TEST] degraded verdict FAIL\r\n");
        return;
    };
    degraded.emit();
    if degraded.verdict == FsckVerdict::Degraded && degraded.nodes_corrupt >= 1 {
        crate::serial_write("[FSCK-TEST] degraded verdict ok\r\n");
    } else {
        crate::serial_write("[FSCK-TEST] degraded verdict FAIL\r\n");
        return;
    }

    // (3) load() на битой ФС → read-only degraded mount.
    let Ok(mut fs) = DunitFs::load(device, start, blocks) else {
        crate::serial_write("[FSCK-TEST] degraded mount load FAIL\r\n");
        return;
    };
    if fs.read_only {
        crate::serial_write("[FSCK-TEST] degraded mount read-only ok\r\n");
    } else {
        crate::serial_write("[FSCK-TEST] degraded mount read-only FAIL\r\n");
        return;
    }

    let survivor = read_whole(&mut fs, "good").unwrap_or_default();
    if survivor == "hello" {
        crate::serial_write("[FSCK-TEST] survivor readable ok\r\n");
    } else {
        crate::serial_write(&format!(
            "[FSCK-TEST] survivor readable FAIL content={}\r\n",
            survivor
        ));
        return;
    }

    if fs.node_index("bad").is_none() {
        crate::serial_write("[FSCK-TEST] corrupt node dropped ok\r\n");
    } else {
        crate::serial_write("[FSCK-TEST] corrupt node dropped FAIL\r\n");
        return;
    }

    // Запись на read-only монтаже отклоняется (open успешен — мутатор нет).
    let write_attempt = match fs.open("good", smoke_append_flags()) {
        Ok(handle) => fs.write(handle, b"x").map(|_| ()),
        Err(e) => Err(e),
    };
    if matches!(write_attempt, Err(VfsError::PermissionDenied)) {
        crate::serial_write("[FSCK-TEST] write rejected ok\r\n");
    } else {
        crate::serial_write("[FSCK-TEST] write rejected FAIL\r\n");
    }
}
/// Entry point вызывается из `drivers::init` ПЕРЕД `auto_mount` (единственный
/// писатель). На первой загрузке (sentinel отсутствует) гоняет деструктивный
/// recovery-тест и провиженит sentinel; на повторной — только читает sentinel,
/// подтверждая персистентность через перезагрузку, и ничего не разрушает.
#[cfg(feature = "boot-smoke-tests")]
pub fn smoke_self_test() {
    let Some((device, start, blocks)) = locate_dunit_partition() else {
        crate::serial_write("[DUNITFS-V2] smoke skipped: no Dunit partition\r\n");
        return;
    };

    let second_boot = match DunitFs::load(device, start, blocks) {
        Ok(fs) => fs.node_index(SMOKE_SENTINEL).is_some(),
        Err(DunitFsError::OutOfMemory) => {
            crate::serial_write("[DUNITFS-V2] smoke skipped: insufficient memory for DunitFS metadata\r\n");
            return;
        }
        Err(_) => false,
    };

    if second_boot {
        match DunitFs::load(device, start, blocks) {
            Ok(mut fs) => {
                let content = read_whole(&mut fs, SMOKE_SENTINEL).unwrap_or_default();
                if content == SMOKE_PAYLOAD {
                    crate::serial_write(&format!(
                        "[DUNITFS-V2] persist reboot verified content={}\r\n",
                        content
                    ));
                } else {
                    crate::serial_write(&format!(
                        "[DUNITFS-V2] persist reboot MISMATCH content={}\r\n",
                        content
                    ));
                }
            }
            Err(_) => crate::serial_write("[DUNITFS-V2] persist reboot load FAIL\r\n"),
        }
        return;
    }

    // Первая загрузка: деструктивный тест восстановления, затем тест fsck +
    // degraded mount, затем чистый формат и запись sentinel, который должна
    // подтвердить следующая загрузка.
    run_recovery_test(device, start, blocks);
    run_fsck_test(device, start, blocks);

    if format(device, start, blocks).is_err() {
        crate::serial_write("[DUNITFS-V2] persist reformat FAIL\r\n");
        return;
    }
    match DunitFs::load(device, start, blocks) {
        Ok(mut fs) => {
            if write_whole(&mut fs, SMOKE_SENTINEL, SMOKE_PAYLOAD.as_bytes()).is_ok() {
                crate::serial_write(&format!(
                    "[DUNITFS-V2] persist first-boot wrote content={}\r\n",
                    SMOKE_PAYLOAD
                ));
            } else {
                crate::serial_write("[DUNITFS-V2] persist first-boot write FAIL\r\n");
            }
        }
        Err(_) => crate::serial_write("[DUNITFS-V2] persist post-format load FAIL\r\n"),
    }
}
