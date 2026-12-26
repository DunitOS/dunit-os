//! Character devices mounted at `/dev`.
use super::vfs::{
    DirEntry, FileHandle, FileStat, FileSystem, FileType, OpenFlags, Result, VfsError,
};
use crate::drivers::audio;
use alloc::collections::BTreeMap;
use alloc::vec::Vec;

#[derive(Clone, Copy, PartialEq, Eq)]
enum DevNodeKind {
    Root,
    Null,
    Zero,
    Random,
    Urandom,
    Audio,
}

impl DevNodeKind {
    fn from_relative(path: &str) -> Option<Self> {
        match path.trim_matches('/') {
            "" => Some(Self::Root),
            "null" => Some(Self::Null),
            "zero" => Some(Self::Zero),
            "random" => Some(Self::Random),
            "urandom" => Some(Self::Urandom),
            "audio" => Some(Self::Audio),
            _ => None,
        }
    }

    fn file_type(self) -> FileType {
        match self {
            Self::Root => FileType::Directory,
            Self::Null | Self::Zero | Self::Random | Self::Urandom | Self::Audio => {
                FileType::Device
            }
        }
    }
}

struct OpenDevHandle {
    kind: DevNodeKind,
    flags: OpenFlags,
    output: Option<audio::Output>,
}

fn audio_error(error: audio::Error) -> VfsError {
    match error {
        audio::Error::Busy => VfsError::Busy,
        audio::Error::WouldBlock => VfsError::WouldBlock,
        audio::Error::Underrun => VfsError::BrokenPipe,
        audio::Error::InvalidPcm => VfsError::InvalidInput,
        audio::Error::NoController | audio::Error::NoOutput => VfsError::NotFound,
        audio::Error::Offline
        | audio::Error::InvalidBar
        | audio::Error::OutOfMemory
        | audio::Error::Timeout(_)
        | audio::Error::ControllerFault => VfsError::IoError,
    }
}

/// Virtual character device filesystem providing POSIX standard `/dev` nodes.
pub struct DevFs {
    handles: BTreeMap<FileHandle, OpenDevHandle>,
    next_handle: FileHandle,
}

impl DevFs {
    pub fn new() -> Self {
        Self {
            handles: BTreeMap::new(),
            next_handle: 1,
        }
    }

    fn alloc_handle(&mut self, kind: DevNodeKind, flags: OpenFlags) -> Result<FileHandle> {
        let handle = self.next_handle;
        let output = if kind == DevNodeKind::Audio {
            if flags != OpenFlags::WRITE {
                return Err(VfsError::InvalidInput);
            }
            Some(audio::Output::open().map_err(audio_error)?)
        } else {
            None
        };
        self.next_handle = self.next_handle.checked_add(1).ok_or(VfsError::IoError)?;
        self.handles.insert(
            handle,
            OpenDevHandle {
                kind,
                flags,
                output,
            },
        );
        Ok(handle)
    }

    fn open_device_node(&mut self, path: &str, flags: OpenFlags) -> Result<FileHandle> {
        let kind = DevNodeKind::from_relative(path).ok_or(VfsError::NotFound)?;
        if kind == DevNodeKind::Root {
            return Err(VfsError::IsADirectory);
        }
        if flags.is_exclusive() && flags.create() {
            return Err(VfsError::AlreadyExists);
        }
        self.alloc_handle(kind, flags)
    }

    fn list_entries() -> [DirEntry; 5] {
        [
            DirEntry::new("null", FileType::Device),
            DirEntry::new("zero", FileType::Device),
            DirEntry::new("random", FileType::Device),
            DirEntry::new("urandom", FileType::Device),
            DirEntry::new("audio", FileType::Device),
        ]
    }
}

impl FileSystem for DevFs {
    fn cap_open(&mut self, path: &str, flags: OpenFlags) -> Result<FileHandle> {
        let kind = DevNodeKind::from_relative(path).ok_or(VfsError::NotFound)?;
        if kind == DevNodeKind::Root {
            if flags.can_write() || flags.create() || flags.trunc() || flags.append() {
                return Err(VfsError::IsADirectory);
            }
            return self.alloc_handle(kind, flags);
        }
        self.open_device_node(path, flags)
    }

    fn cap_child(
        &mut self,
        parent: FileHandle,
        path: &str,
        flags: OpenFlags,
    ) -> Result<FileHandle> {
        if !super::file_cap::relative(path) {
            return Err(VfsError::InvalidPath);
        }
        let parent_kind = self
            .handles
            .get(&parent)
            .ok_or(VfsError::InvalidDescriptor)?
            .kind;
        if parent_kind != DevNodeKind::Root {
            return Err(VfsError::NotADirectory);
        }
        self.open_device_node(path, flags)
    }

    fn cap_readdir(&mut self, handle: FileHandle) -> Result<Vec<DirEntry>> {
        let kind = self
            .handles
            .get(&handle)
            .ok_or(VfsError::InvalidDescriptor)?
            .kind;
        if kind != DevNodeKind::Root {
            return Err(VfsError::NotADirectory);
        }
        Ok(Self::list_entries().to_vec())
    }

    fn open(&mut self, path: &str, flags: OpenFlags) -> Result<FileHandle> {
        self.open_device_node(path, flags)
    }

    fn read(&mut self, handle: FileHandle, buf: &mut [u8]) -> Result<usize> {
        let entry = self
            .handles
            .get(&handle)
            .ok_or(VfsError::InvalidDescriptor)?;
        if !entry.flags.can_read() {
            return Err(VfsError::PermissionDenied);
        }
        match entry.kind {
            DevNodeKind::Root => Err(VfsError::IsADirectory),
            DevNodeKind::Null => Ok(0),
            DevNodeKind::Zero => {
                buf.fill(0);
                Ok(buf.len())
            }
            DevNodeKind::Random | DevNodeKind::Urandom => {
                let count = buf.len().min(crate::entropy::RESEED_BYTES);
                // The native musl blocking read adapter retries EAGAIN
                // through generic VFS poll (which has no entropy wait/wakeup).
                // Report explicit device I/O unavailability instead of a
                // misleading readable notification and an unbounded retry.
                crate::entropy::try_fill_bytes(&mut buf[..count])
                    .map_err(|_| VfsError::IoError)?;
                Ok(count)
            }
            DevNodeKind::Audio => Err(VfsError::PermissionDenied),
        }
    }

    fn write(&mut self, handle: FileHandle, buf: &[u8]) -> Result<usize> {
        let entry = self
            .handles
            .get(&handle)
            .ok_or(VfsError::InvalidDescriptor)?;
        if !entry.flags.can_write() {
            return Err(VfsError::PermissionDenied);
        }
        match entry.kind {
            DevNodeKind::Root => Err(VfsError::IsADirectory),
            DevNodeKind::Null | DevNodeKind::Zero => Ok(buf.len()),
            DevNodeKind::Random | DevNodeKind::Urandom => {
                let sample = buf.len().min(64);
                if sample > 0 {
                    crate::entropy::mix_untrusted_bytes(&buf[..sample]);
                }
                Ok(buf.len())
            }
            DevNodeKind::Audio => entry
                .output
                .as_ref()
                .ok_or(VfsError::InvalidDescriptor)?
                .write(buf)
                .map_err(audio_error),
        }
    }

    fn append_write(&mut self, handle: FileHandle, buf: &[u8]) -> Result<usize> {
        // Device seek is a stateless compatibility check (0 for seekable
        // pseudo-devices, Unsupported for audio). Keep its existing result.
        self.seek(handle, 0, 2)?;
        self.write(handle, buf)
    }

    fn fsync(&mut self, handle: FileHandle) -> Result<()> {
        let entry = self
            .handles
            .get(&handle)
            .ok_or(VfsError::InvalidDescriptor)?;
        if let Some(output) = &entry.output {
            output.drain().map_err(audio_error)?;
        }
        Ok(())
    }

    fn close(&mut self, handle: FileHandle) -> Result<()> {
        self.handles
            .remove(&handle)
            .map(|_| ())
            .ok_or(VfsError::InvalidDescriptor)
    }

    fn readdir(&mut self, path: &str) -> Result<Vec<DirEntry>> {
        match DevNodeKind::from_relative(path) {
            Some(DevNodeKind::Root) => Ok(Self::list_entries().to_vec()),
            Some(_) => Err(VfsError::NotADirectory),
            None => Err(VfsError::NotFound),
        }
    }

    fn readdir_into(&mut self, path: &str, entries: &mut [DirEntry]) -> Result<usize> {
        match DevNodeKind::from_relative(path) {
            Some(DevNodeKind::Root) => {
                let list = Self::list_entries();
                let count = list.len().min(entries.len());
                entries[..count].copy_from_slice(&list[..count]);
                Ok(count)
            }
            Some(_) => Err(VfsError::NotADirectory),
            None => Err(VfsError::NotFound),
        }
    }

    fn create(&mut self, path: &str) -> Result<()> {
        if DevNodeKind::from_relative(path).is_some() {
            Err(VfsError::AlreadyExists)
        } else {
            Err(VfsError::PermissionDenied)
        }
    }

    fn mkdir(&mut self, _path: &str) -> Result<()> {
        Err(VfsError::PermissionDenied)
    }

    fn remove(&mut self, _path: &str) -> Result<()> {
        Err(VfsError::PermissionDenied)
    }

    fn truncate(&mut self, path: &str) -> Result<()> {
        match DevNodeKind::from_relative(path) {
            Some(DevNodeKind::Root) => Err(VfsError::IsADirectory),
            Some(DevNodeKind::Audio) => Err(VfsError::Unsupported),
            Some(_) => Ok(()),
            None => Err(VfsError::NotFound),
        }
    }

    fn stat(&mut self, path: &str) -> Result<FileStat> {
        let kind = DevNodeKind::from_relative(path).ok_or(VfsError::NotFound)?;
        Ok(FileStat {
            file_type: kind.file_type(),
            size: 0,
        })
    }

    fn seek(&mut self, handle: FileHandle, _offset: i64, _whence: u32) -> Result<u64> {
        let entry = self
            .handles
            .get(&handle)
            .ok_or(VfsError::InvalidDescriptor)?;
        if entry.kind == DevNodeKind::Root {
            return Err(VfsError::IsADirectory);
        }
        if entry.kind == DevNodeKind::Audio {
            return Err(VfsError::Unsupported);
        }
        Ok(0)
    }

    fn stat_handle(&mut self, handle: FileHandle) -> Result<FileStat> {
        let entry = self
            .handles
            .get(&handle)
            .ok_or(VfsError::InvalidDescriptor)?;
        Ok(FileStat {
            file_type: entry.kind.file_type(),
            size: 0,
        })
    }
}
