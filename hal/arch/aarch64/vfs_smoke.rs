//! Exercise real common VFS namespace/open descriptions against the published
//! ARM root. No task FDs, fabricated DevFS, installed root, or process authority.
use crate::fs::{root, vfs::{self, FileType, OpenFlags, VfsError}};
use alloc::{format, sync::Arc};
use core::fmt::Write;

pub(super) fn run(uart: &mut impl Write) -> Option<()> {
    vfs::init().ok()?;
    if vfs::init() != Err(VfsError::AlreadyExists) { return None; }
    let backend = Arc::as_ptr(root::ROOT_MEMFS.get()?) as usize;
    let baseline = vfs::root_memfs_stats();
    // Normalization is the same bounded traversal as x86: no distinct ARM
    // path parser. /dev is only a base directory until a real device mount.
    if vfs::normalize_path("../tmp//./", "/persist").ok()? != "/tmp"
        || vfs::stat_path("/dev").ok()?.file_type != FileType::Directory
        || vfs::open_path("/", "/dev/audio", OpenFlags::READ) != Err(VfsError::NotFound)
        || vfs::open_path("/", "/", OpenFlags::READ) != Err(VfsError::IsADirectory) {
        return None;
    }
    let create = OpenFlags::from_bits(OpenFlags::WRITE.bits() | OpenFlags::CREATE.bits());
    let no_file = "/tmp/.green-tea-vfs-readonly-check";
    if vfs::stat_path(no_file) != Err(VfsError::NotFound)
        || vfs::open_path("/", no_file, create) != Err(VfsError::Unsupported)
        || vfs::stat_path(no_file) != Err(VfsError::NotFound) {
        return None;
    }
    let mut files = 0usize;
    let mut total_bytes = 0usize;
    let mut images = 0usize;
    if let Some(archive) = crate::initrd::get_initrd() {
        for entry in archive.entries() {
            let (parent, leaf) = entry.name.rsplit_once('/')?;
            let parent = if parent.is_empty() { "/" } else { parent };
            let relative = format!("./{}", leaf);
            let stat = vfs::stat_path(&entry.name).ok()?;
            if stat.file_type != FileType::File || stat.size != entry.data.len() {
                return None;
            }
            // No write or truncate can get through the read-only admission,
            // even though the underlying production MemFS supports mutations.
            let truncate = OpenFlags::from_bits(OpenFlags::WRITE.bits() | OpenFlags::TRUNC.bits());
            if vfs::open_path(parent, &relative, truncate) != Err(VfsError::Unsupported)
                || vfs::stat_path(&entry.name).ok()? != stat {
                return None;
            }
            let fd = vfs::open_path(parent, &relative, OpenFlags::READ).ok()?;
            let second = vfs::open_path("/", &entry.name, OpenFlags::READ).ok()?;
            let file = vfs::pin_file(fd).ok()?;
            let other = vfs::pin_file(second).ok()?;
            let (open_stat, key) = file.mapping_info().ok()?;
            if open_stat != stat || key?.0 != backend || Arc::ptr_eq(&file, &other) {
                return None;
            }
            let mut probe = [0u8; 17];
            let n = probe.len().min(entry.data.len());
            if file.read(&mut probe[..n]).ok()? != n || probe[..n] != entry.data[..n]
                || other.read(&mut probe[..n]).ok()? != n || probe[..n] != entry.data[..n]
                || file.read_at(0, &mut probe[..n]).ok()? != n || probe[..n] != entry.data[..n]
                || file.seek(0, 1).ok()? != n as u64 || other.seek(0, 1).ok()? != n as u64
                || file.seek(0, 0).ok()? != 0 {
                return None;
            }
            drop(other);
            // Native kernel owner reference accounting (not a fabricated
            // process table). The second description remains until last close.
            vfs::get_vfs()?.retain(second).ok()?;
            vfs::close_fd(second).ok()?;
            drop(vfs::pin_file(second).ok()?);
            vfs::close_fd(second).ok()?;
            if !matches!(vfs::pin_file(second), Err(VfsError::InvalidDescriptor)) {
                return None;
            }
            // A pinned backend description outlives removal of its numeric
            // namespace FD. Read it through EOF after actual close_fd.
            vfs::close_fd(fd).ok()?;
            if !matches!(vfs::pin_file(fd), Err(VfsError::InvalidDescriptor)) {
                return None;
            }
            let mut scratch = [0u8; 4096];
            for expected in entry.data.chunks(scratch.len()) {
                if file.read(&mut scratch[..expected.len()]).ok()? != expected.len()
                    || &scratch[..expected.len()] != expected {
                    return None;
                }
            }
            if file.read(&mut scratch).ok()? != 0 { return None; }
            drop(file);
            // The common bounded regular-file image reader used by native
            // exec, without admitting or claiming any process execution yet.
            if entry.data.starts_with(&crate::elf_decoder::ELF_MAGIC) {
                let (canonical, bytes) = vfs::read_exec_image(parent, &relative, entry.data.len()).ok()?;
                if canonical != entry.name || bytes.as_slice() != entry.data
                    || !matches!(vfs::read_exec_image("/", &entry.name, entry.data.len()-1), Err(VfsError::FileTooBig)) {
                    return None;
                }
                images += 1;
            }
            let kernel_file = vfs::open_kernel_file(parent, &relative).ok()?;
            if kernel_file.read(&mut probe[..n]).ok()? != n || probe[..n] != entry.data[..n] {
                return None;
            }
            drop(kernel_file);
            if root::uses_static_storage(&entry.name)
                && vfs::static_file(&entry.name)?.as_ptr() != entry.data.as_ptr() {
                return None;
            }
            crate::fs::owner_refs::check_owner_lifecycle(parent, &relative, entry.data)?;
            files += 1;
            total_bytes = total_bytes.checked_add(entry.data.len())?;
        }
    }
    {
        let mut namespace = vfs::get_vfs()?;
        let entries = namespace.readdir_at("/", "/").ok()?;
        if entries.iter().all(|e| e.name() != "persist") || namespace.open_file_count() != 0 {
            return None;
        }
    }
    let end = vfs::root_memfs_stats();
    if end.open_handles != baseline.open_handles || end.open_handles != 0
        || end.files != baseline.files || end.bytes != baseline.bytes {
        return None;
    }
    writeln!(uart, "[ARM-VFS] shared read-only namespace: files={} payload={} bytes; root identity+relative paths+exact readback OK", files, total_bytes).ok()?;
    writeln!(uart, "[ARM-VFS] independent cursors, read_at, retained/pinned descriptions, failed mutation+no leaks; bounded ELF files={} PASS", images).ok()?;
    if files != 0 {
        writeln!(uart, "[ARM-VFS-OWNER] real open descriptions={} dup/inherit/partial rollback/transfer accounting/last close/pin lifetime PASS", files).ok()?;
    } else {
        let mut empty = crate::fs::owner_refs::OwnerRefs::default();
        if empty.release_all() != 0 || empty.detach_local(0).is_some() {
            return None;
        }
        writeln!(uart, "[ARM-VFS-OWNER] no archive descriptions; empty namespace retirement PASS").ok()?;
    }
    Some(())
}
