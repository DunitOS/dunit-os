//! Qualify the actual common MemFS backend populated from the immutable
//! store. No fabricated mount registry, device namespace or process API.
use crate::fs::{root, types::{FileSystem, FileType, OpenFlags, VfsError}};
use alloc::sync::Arc;
use core::fmt::Write;

pub(super) fn run(uart: &mut impl Write) -> Option<()> {
    let (backend, has_archive) = root::prepare();
    let mut checked = 0usize;
    let mut checked_bytes = 0usize;
    let mut static_count = 0usize;
    {
        let mut fs = backend.lock();
        if let Some(archive) = crate::initrd::get_initrd() {
            for entry in archive.entries() {
                let stat = fs.stat(&entry.name).ok()?;
                if stat.file_type != FileType::File || stat.size != entry.data.len() {
                    return None;
                }
                if root::uses_static_storage(&entry.name) {
                    let data = fs.static_file(&entry.name)?;
                    if data.as_ptr() != entry.data.as_ptr() || data.len() != entry.data.len() {
                        return None;
                    }
                    static_count += 1;
                } else if fs.static_file(&entry.name).is_some() {
                    return None;
                }
                let handle = fs.open(&entry.name, OpenFlags::READ).ok()?;
                let mut scratch = [0u8; 4096];
                for expected in entry.data.chunks(scratch.len()) {
                    if fs.read(handle, &mut scratch[..expected.len()]).ok()? != expected.len()
                        || &scratch[..expected.len()] != expected {
                        return None;
                    }
                }
                if fs.read(handle, &mut scratch).ok()? != 0 { return None; }
                fs.close(handle).ok()?;
                checked += 1;
                checked_bytes = checked_bytes.checked_add(entry.data.len())?;
            }
        }
        if has_archive != (checked != 0) || fs.stats().files as usize != checked
            || fs.stats().bytes as usize != checked_bytes
            || fs.stat("/persist").ok()?.file_type != FileType::Directory {
            return None;
        }
        // Exclusive temporary names, real writable file and open-description
        // lifetime across rename/unlink. No application names or other policy.
        const FROM: &str = "/tmp/.green-tea-memfs-check-a";
        const TO: &str = "/tmp/.green-tea-memfs-check-b";
        const TEXT: &[u8] = b"shared root file readback";
        let flags = OpenFlags::from_bits(OpenFlags::READ_WRITE.bits() | OpenFlags::CREATE.bits() | OpenFlags::EXCL.bits());
        if fs.stat(FROM) != Err(VfsError::NotFound) || fs.stat(TO) != Err(VfsError::NotFound) {
            return None;
        }
        let handle = fs.open(FROM, flags).ok()?;
        if fs.open(FROM, flags) != Err(VfsError::AlreadyExists) || fs.write(handle, TEXT).ok()? != TEXT.len() {
            return None;
        }
        fs.rename(FROM, TO).ok()?;
        if fs.stat(FROM) != Err(VfsError::NotFound) || fs.stat(TO).ok()?.size != TEXT.len() {
            return None;
        }
        fs.remove(TO).ok()?;
        if fs.stat(TO) != Err(VfsError::NotFound) || fs.seek(handle, 0, 0).ok()? != 0 {
            return None;
        }
        let mut result = [0u8; TEXT.len()];
        if fs.read(handle, &mut result).ok()? != TEXT.len() || &result != TEXT { return None; }
        fs.close(handle).ok()?;
        if fs.stats().open_handles != 0 || fs.stats().files as usize != checked || fs.stats().bytes as usize != checked_bytes {
            return None;
        }
    }
    root::ROOT_MEMFS.set(backend.clone()).ok()?;
    if !Arc::ptr_eq(root::ROOT_MEMFS.get()?, &backend) { return None; }
    writeln!(uart, "[ARM-MEMFS] common root backend: files={} payload={} bytes; static={} zero-copy; exact readback OK", checked, checked_bytes, static_count).ok()?;
    writeln!(uart, "[ARM-MEMFS] real create/write/exclusive/rename/unlink/open-description readback PASS; direct MemFS backend").ok()?;
    Some(())
}
