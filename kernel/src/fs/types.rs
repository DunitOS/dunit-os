//! Architecture-neutral filesystem backend contract. The VFS re-exports
//! these exact types; backends never depend on platform/driver services.
use alloc::vec::Vec;
use core::fmt;

pub type FileDescriptor = u32;
pub type FileHandle = usize;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenFlags {
    bits: u32,
}

impl OpenFlags {
    pub const READ: Self = Self { bits: 1 << 0 };
    pub const WRITE: Self = Self { bits: 1 << 1 };
    pub const CREATE: Self = Self { bits: 1 << 2 };
    pub const TRUNC: Self = Self { bits: 1 << 3 };
    pub const APPEND: Self = Self { bits: 1 << 4 };
    /// Exclusive create: with CREATE, fail (AlreadyExists -> EEXIST) if the path
    /// already exists. Backs POSIX O_EXCL (atomic create used by mkstemp/tcc).
    pub const EXCL: Self = Self { bits: 1 << 5 };
    pub const READ_WRITE: Self = Self {
        bits: Self::READ.bits | Self::WRITE.bits,
    };

    const VALID_BITS: u32 = Self::READ.bits
        | Self::WRITE.bits
        | Self::CREATE.bits
        | Self::TRUNC.bits
        | Self::APPEND.bits
        | Self::EXCL.bits;

    pub const fn from_bits(bits: u32) -> Self {
        Self { bits }
    }

    pub const fn bits(self) -> u32 {
        self.bits
    }

    pub const fn contains(self, other: Self) -> bool {
        (self.bits & other.bits) == other.bits
    }

    pub const fn can_read(self) -> bool {
        self.contains(Self::READ)
    }

    pub const fn can_write(self) -> bool {
        self.contains(Self::WRITE)
    }

    pub const fn create(self) -> bool {
        self.contains(Self::CREATE)
    }

    pub const fn trunc(self) -> bool {
        self.contains(Self::TRUNC)
    }

    pub const fn append(self) -> bool {
        self.contains(Self::APPEND)
    }

    pub const fn is_exclusive(self) -> bool {
        self.contains(Self::EXCL)
    }

    pub const fn is_valid(self) -> bool {
        let has_unknown = (self.bits & !Self::VALID_BITS) != 0;
        let has_access_mode = self.can_read() || self.can_write();
        let write_only_modifiers_ok = (!self.trunc() && !self.append()) || self.can_write();
        // EXCL is only meaningful together with CREATE; reject it alone rather
        // than silently ignore it (M6.1: no quiet no-op).
        let excl_needs_create = !self.is_exclusive() || self.create();

        !has_unknown && has_access_mode && write_only_modifiers_ok && excl_needs_create
    }
}

/// Advisory access in the existing native namespace. Not an ownership or
/// POSIX mode query; success does not mint a handle or reserve an operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PathAccess(u8);

impl PathAccess {
    pub const SEARCH: u8 = 1;
    pub const WRITE: u8 = 2;
    pub const READ: u8 = 4;
    pub fn from_wire(bits: u64) -> Result<Self> {
        if bits & !((Self::READ | Self::WRITE | Self::SEARCH) as u64) != 0 {
            return Err(VfsError::InvalidInput);
        }
        Ok(Self(bits as u8))
    }
    pub const fn existence_only(self) -> bool { self.0 == 0 }
    pub const fn write(self) -> bool { self.0 & Self::WRITE != 0 }
    pub const fn search(self) -> bool { self.0 & Self::SEARCH != 0 }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileType {
    File,
    Directory,
    Device,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DirEntry {
    name: [u8; Self::NAME_CAPACITY],
    name_len: usize,
    pub file_type: FileType,
}

impl DirEntry {
    pub(crate) const NAME_CAPACITY: usize = 64;
    pub const fn empty() -> Self {
        Self {
            name: [0; Self::NAME_CAPACITY],
            name_len: 0,
            file_type: FileType::File,
        }
    }

    pub fn new(name: &str, file_type: FileType) -> Self {
        let mut entry = Self {
            name: [0; Self::NAME_CAPACITY],
            name_len: 0,
            file_type,
        };
        let bytes = name.as_bytes();
        let len = bytes.len().min(entry.name.len());
        let mut idx = 0;
        while idx < len {
            entry.name[idx] = bytes[idx];
            idx += 1;
        }
        entry.name_len = len;
        entry
    }

    pub fn name(&self) -> &str {
        core::str::from_utf8(&self.name[..self.name_len]).unwrap_or("<invalid>")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileStat {
    pub file_type: FileType,
    pub size: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VfsError {
    NotFound,
    PermissionDenied,
    InvalidDescriptor,
    AlreadyExists,
    NotADirectory,
    IsADirectory,
    InvalidPath,
    Unsupported,
    IoError,
    OutOfMemory,
    NoSpace,
    DirectoryNotEmpty,
    FileTooBig,
    InvalidInput,
    Busy,
    WouldBlock,
    BrokenPipe,
}

impl fmt::Display for VfsError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            VfsError::NotFound => write!(f, "File not found"),
            VfsError::PermissionDenied => write!(f, "Permission denied"),
            VfsError::InvalidDescriptor => write!(f, "Invalid file descriptor"),
            VfsError::AlreadyExists => write!(f, "File already exists"),
            VfsError::NotADirectory => write!(f, "Not a directory"),
            VfsError::IsADirectory => write!(f, "Is a directory"),
            VfsError::InvalidPath => write!(f, "Invalid path"),
            VfsError::Unsupported => write!(f, "Operation unsupported"),
            VfsError::IoError => write!(f, "I/O error"),
            VfsError::OutOfMemory => write!(f, "Out of memory"),
            VfsError::NoSpace => write!(f, "No space left on device"),
            VfsError::DirectoryNotEmpty => write!(f, "Directory not empty"),
            VfsError::FileTooBig => write!(f, "File too large"),
            VfsError::InvalidInput => write!(f, "Invalid input"),
            VfsError::Busy => write!(f, "Device busy"),
            VfsError::WouldBlock => write!(f, "Operation would block"),
            VfsError::BrokenPipe => write!(f, "Broken pipe"),
        }
    }
}

pub type Result<T> = core::result::Result<T, VfsError>;

pub trait FileSystem: Send {
    /// Capability anchors are backend-owned open descriptions, including directories.
    /// Unsupported backends must fail rather than resolving an ambient path later.
    fn cap_relation(&mut self,_source:FileHandle,_destination:FileHandle)->Result<dunit_file_cap_abi::Relation>{Err(VfsError::Unsupported)}
    fn cap_open(&mut self, _path: &str, _flags: OpenFlags) -> Result<FileHandle> { Err(VfsError::Unsupported) }
    fn cap_child(&mut self, _parent: FileHandle, _path: &str, _flags: OpenFlags) -> Result<FileHandle> { Err(VfsError::Unsupported) }
    fn cap_readdir(&mut self, _handle: FileHandle) -> Result<Vec<DirEntry>> { Err(VfsError::Unsupported) }
    fn cap_remove(&mut self, _handle: FileHandle) -> Result<()> { Err(VfsError::Unsupported) }
    fn cap_move_to(&mut self, _source: FileHandle, _destination: FileHandle, _leaf: &str) -> Result<()> { Err(VfsError::Unsupported) }
    fn cap_create_child(&mut self, _parent: FileHandle, _leaf: &str, _kind: FileType, _flags: OpenFlags) -> Result<FileHandle> { Err(VfsError::Unsupported) }
    fn open(&mut self, path: &str, flags: OpenFlags) -> Result<FileHandle>;
    fn read(&mut self, handle: FileHandle, buf: &mut [u8]) -> Result<usize>;
    fn write(&mut self, handle: FileHandle, buf: &[u8]) -> Result<usize>;
    /// Append to the current end within the backend's write transaction.
    /// A failed regular-file write must not move its shared handle cursor.
    /// Backends that do not implement append fail explicitly; the VFS must
    /// never emulate append by pre-seeking a cursor before a fallible write.
    fn append_write(&mut self, _handle: FileHandle, _buf: &[u8]) -> Result<usize> {
        Err(VfsError::Unsupported)
    }
    /// Consumes a valid backend handle, even if a final metadata flush
    /// subsequently fails. InvalidDescriptor means no live backend handle
    /// remains (for example one already invalidated by that filesystem).
    fn close(&mut self, handle: FileHandle) -> Result<()>;
    fn readdir(&mut self, path: &str) -> Result<Vec<DirEntry>>;
    fn readdir_into(&mut self, path: &str, entries: &mut [DirEntry]) -> Result<usize>;
    fn create(&mut self, path: &str) -> Result<()>;
    fn mkdir(&mut self, path: &str) -> Result<()>;
    fn remove(&mut self, path: &str) -> Result<()>;
    /// Remove an empty directory. Filesystems that cannot support it inherit the
    /// default (Unsupported).
    fn remove_dir(&mut self, _path: &str) -> Result<()> {
        Err(VfsError::Unsupported)
    }
    fn truncate(&mut self, path: &str) -> Result<()>;
    fn stat(&mut self, path: &str) -> Result<FileStat>;
    /// Backends explicitly qualify their own effective access policy. Mere
    /// existence, file kind or a writable open flag cannot prove write access.
    fn path_access(&mut self, path: &str, mode: PathAccess) -> Result<()> {
        self.stat(path)?;
        if mode.existence_only() { Ok(()) } else { Err(VfsError::Unsupported) }
    }


    /// Rename/move an entry within this filesystem. Filesystems that cannot
    /// support it (device/proc/read-only backends) inherit this default.
    fn rename(&mut self, _old: &str, _new: &str) -> Result<()> {
        Err(VfsError::Unsupported)
    }

    /// Reposition the read/write offset of an open handle. `whence`: 0=SET,
    /// 1=CUR, 2=END (POSIX lseek). Returns the resulting absolute offset.
    /// Filesystems that cannot support it inherit the default (Unsupported).
    fn seek(&mut self, _handle: FileHandle, _offset: i64, _whence: u32) -> Result<u64> {
        Err(VfsError::Unsupported)
    }

    /// Stat an open handle (fstat). Filesystems that cannot support it inherit
    /// the default (Unsupported).
    fn stat_handle(&mut self, _handle: FileHandle) -> Result<FileStat> {
        Err(VfsError::Unsupported)
    }

    /// Flush any buffered metadata/data for an open handle to stable storage.
    /// In-memory and mechanism filesystems have nothing to flush and inherit
    /// this no-op; persistent backends (DunitFS) override it to commit.
    fn fsync(&mut self, _handle: FileHandle) -> Result<()> {
        Ok(())
    }

    /// Set the length of an open handle's file to `len` (ftruncate): grow with
    /// zero bytes or shrink, without moving the handle's read/write offset. The
    /// handle must be writable. Filesystems that cannot support it inherit the
    /// default (Unsupported).
    fn ftruncate_handle(&mut self, _handle: FileHandle, _len: u64) -> Result<()> {
        Err(VfsError::Unsupported)
    }

    /// Stable `(inode_or_node, mutation_version)` identity for shared page cache lookup.
    fn cache_identity(&mut self, _handle: FileHandle) -> Option<u64> {
        None
    }
}

pub(super) fn relative(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 255
        && !path.as_bytes().contains(&0)
        && !path
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
}
