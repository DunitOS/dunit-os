//! Versioned on-disk boot contract. The kernel knows the initial program,
//! layout marker and mountpoint types, not the userspace service manifest.
use crate::fs::vfs::{FileSystem, FileType, OpenFlags, VfsError};
use alloc::vec::Vec;

pub(super) const INIT_PATH: &str = "/system/bin/init";
pub(super) const MAX_INIT_FILE_BYTES: usize = 8 * 1024 * 1024;
pub(super) const MAX_INIT_MAPPED_BYTES: usize = 32 * 1024 * 1024;
const MARKER_PATH: &str = "/system/share/dunit-layout.v1";
const MARKER: &[u8] = b"DUNIT-LAYOUT-V1\n";

pub(super) const DWM_PATH: &str = "/system/bin/gui_server";
const DWM_MARKER_PATH: &str = "/system/share/dunit-dwm.v1";
const DWM_MARKER: &[u8] = b"DUNIT-DWM-V1\n";

fn verify_layout(fs: &mut impl FileSystem) -> Result<(), &'static str> {
    for directory in [
        "/dev", "/devices", "/persist", "/run", "/tmp", "/users", "/var", "/apps",
        "/system", "/system/bin", "/system/lib", "/system/services", "/system/share",
    ] {
        if !fs.stat(directory).is_ok_and(|stat| stat.file_type == FileType::Directory) {
            return Err("system-layout");
        }
    }
    let marker = read_regular_bounded(fs, MARKER_PATH, MARKER.len())
        .map_err(|_| "system-layout")?;
    if marker != MARKER {
        return Err("system-layout");
    }
    Ok(())
}

pub(super) fn verified_init_bytes(fs: &mut impl FileSystem) -> Result<Vec<u8>, &'static str> {
    verify_layout(fs)?;
    read_regular_bounded(fs, INIT_PATH, MAX_INIT_FILE_BYTES)
        .map_err(|error| match error {
            VfsError::NotFound | VfsError::IsADirectory | VfsError::FileTooBig
            | VfsError::InvalidInput => "session-init-file",
            VfsError::OutOfMemory => "session-init-memory",
            _ => "session-init-read",
        })
}

pub(super) fn has_dwm_layout(fs: &mut impl FileSystem) -> Result<bool, &'static str> {
    match fs.stat(DWM_MARKER_PATH) {
        Err(VfsError::NotFound) => Ok(false),
        Err(_) => Err("session-dwm-layout"),
        Ok(_) => {
            let marker = read_regular_bounded(fs, DWM_MARKER_PATH, DWM_MARKER.len())
                .map_err(|_| "session-dwm-layout")?;
            if marker == DWM_MARKER { Ok(true) } else { Err("session-dwm-layout") }
        }
    }
}

pub(super) fn verified_dwm_bytes(fs: &mut impl FileSystem) -> Result<Vec<u8>, &'static str> {
    verify_layout(fs)?;
    let marker = read_regular_bounded(fs, DWM_MARKER_PATH, DWM_MARKER.len())
        .map_err(|_| "session-dwm-layout")?;
    if marker != DWM_MARKER {
        return Err("session-dwm-layout");
    }
    read_regular_bounded(fs, DWM_PATH, MAX_INIT_FILE_BYTES).map_err(|_| "session-dwm-file")
}

fn read_regular_bounded(fs: &mut impl FileSystem, path: &str, max: usize) -> Result<Vec<u8>, VfsError> {
    let stat = fs.stat(path)?;
    if stat.file_type != FileType::File {
        return Err(VfsError::IsADirectory);
    }
    if stat.size == 0 || stat.size > max {
        return Err(VfsError::FileTooBig);
    }
    let mut buffer = Vec::new();
    buffer.try_reserve_exact(stat.size).map_err(|_| VfsError::OutOfMemory)?;
    buffer.resize(stat.size, 0);
    let handle = fs.open(path, OpenFlags::READ)?;
    let result = (|| {
        let mut done = 0;
        while done < stat.size {
            let count = fs.read(handle, &mut buffer[done..])?;
            if count == 0 || count > stat.size - done {
                return Err(VfsError::IoError);
            }
            done += count;
        }
        let mut extra = [0];
        if fs.read(handle, &mut extra)? != 0 {
            return Err(VfsError::IoError);
        }
        Ok(buffer)
    })();
    let closed = fs.close(handle);
    result.and_then(|data| closed.map(|()| data))
}

fn read_managed_root(fs:&mut impl FileSystem,path:&str,magic:&str)->Result<Option<alloc::string::String>, &'static str> {
    match fs.stat(path) { Err(VfsError::NotFound)=>return Ok(None), Ok(_)=>{}, Err(_)=>return Err("managed-root-stat") }
    let bytes=read_regular_bounded(fs,path,160).map_err(|_|"managed-root-read")?;
    let text=core::str::from_utf8(&bytes).map_err(|_|"managed-root-format")?;
    let root=text.strip_prefix(magic).and_then(|v|v.strip_suffix('\n')).ok_or("managed-root-format")?;
    if root.is_empty() || root.len()>120 || root.split('/').any(|p|p.is_empty()||p.len()>64||
        !p.bytes().all(|b|b.is_ascii_lowercase()||b.is_ascii_digit()||matches!(b,b'-'|b'_'))) {
        return Err("managed-root-format");
    }
    let mut owned=alloc::string::String::new(); owned.try_reserve_exact(root.len()).map_err(|_|"managed-root-memory")?;
    owned.push_str(root); Ok(Some(owned))
}

pub(super) fn verified_managed_root(fs:&mut impl FileSystem)->Result<Option<alloc::string::String>, &'static str> {
    read_managed_root(fs,crate::fs::dunitfs::MANAGED_ROOT_MARKER,"DUNIT-MANAGED-ROOT-V1\n")
}

#[cfg(feature="private-managed-storage-fixture")]
pub(super) fn verified_managed_fixture(fs:&mut impl FileSystem)->Result<Option<alloc::string::String>, &'static str> {
    read_managed_root(fs,"/system/share/dunit-managed-fixture.v1","DUNIT-MANAGED-FIXTURE-V1\n")
}

/// Optional sealed network-service opt-in. No grant is issued by validation.
pub(super) fn verified_network_root(fs:&mut impl FileSystem)->Result<bool,&'static str>{
    const MARKER:&[u8]=b"DUNIT-INSTALLED-NETWORK-V1\n";
    let path=crate::fs::dunitfs::NETWORK_ROOT_MARKER;
    match fs.stat(path){
        Err(VfsError::NotFound)=>return Ok(false),
        Err(_)=>return Err("network-root-stat"),
        Ok(_)=>{},
    }
    let bytes=read_regular_bounded(fs,path,MARKER.len()).map_err(|_|"network-root-read")?;
    if bytes!=MARKER{return Err("network-root-format")}
    Ok(true)
}
