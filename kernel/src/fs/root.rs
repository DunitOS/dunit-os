//! The real archive-backed root MemFS owner, shared by every architecture.
//! Devices and VFS mount resolution remain separate mechanisms.
use super::{memfs::MemFs, types::FileSystem};
use crate::sync::{OnceCell, SpinLock};
use alloc::{string::String, sync::Arc};

pub(crate) static ROOT_MEMFS: OnceCell<Arc<SpinLock<MemFs>>> = OnceCell::new();

/// The established boot population policy; static assets and sealed services
/// retain the module slice, ordinary files remain writable copies.
pub(crate) fn uses_static_storage(path: &str) -> bool {
    path.starts_with("/assets/") || MemFs::boot_service_path(path)
}

/// Create every intermediate directory for `path` (all components except the
/// last) in the root MemFS, idempotently. MemFS `mkdir` is not recursive and
/// rejects an existing or base directory with `AlreadyExists`, so each level is
/// created top-down and errors are ignored. The archive ships files in
/// path-sorted order, but this routine does not rely on that.
fn ensure_parent_dirs(memfs: &mut MemFs, path: &str) {
    let trimmed = path.trim_matches('/');
    let mut parts = trimmed.split('/').peekable();
    let mut prefix = String::new();
    while let Some(part) = parts.next() {
        if parts.peek().is_none() {
            break; // the last component is the file itself, not a directory
        }
        prefix.push('/');
        prefix.push_str(part);
        let _ = memfs.mkdir(&prefix);
    }
}

/// Construct the root backend completely before the owning platform publishes
/// it. Both architectures mount this exact Arc. Platform device backends
/// are added separately when their hardware/runtime is available.
pub(crate) fn prepare() -> (Arc<SpinLock<MemFs>>, bool) {
    let root = Arc::new(SpinLock::new(MemFs::empty()));
    let mut memfs = root.lock();
    let has_archive = if let Some(initrd) = crate::initrd::get_initrd() {
        for entry in initrd.entries() {
            ensure_parent_dirs(&mut memfs, &entry.name);
            if uses_static_storage(&entry.name) {
                memfs.add_static_file(&entry.name, entry.data);
            } else {
                memfs.add_file(&entry.name, entry.data.to_vec());
            }
        }
        true
    } else { false };
    memfs.seal_boot_services();
    // Kernel-seeded writable nodes that are not shipped in the archive.
    let _ = memfs.mkdir("/persist");
    drop(memfs);
    (root, has_archive)
}
