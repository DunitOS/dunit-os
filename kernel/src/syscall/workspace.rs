//! Private volatile workspace service. No global VFS paths, transferable descriptors,
//! global owner/mode query or user-selected principal/slot. Every operation derives
//! its ordinary actor and slot from the current registered process owner.
use super::*;
use crate::fs::vfs::FileType;
use crate::fs::memfs::owned_workspace::{DIRECTORY_MAX_RECORDS, DIRECTORY_RECORD_BYTES};

#[path = "workspace_numbers.rs"]
mod numbers;
use numbers::Operation;

const MAX_IO: usize = 64 * 1024;
const MAX_RELATIVE_PATH: usize = 255;

fn dispatch_checked(op: u64, path: u64, path_len: u64, a: u64, b: u64, c: u64) -> Result<i64, i64> {
    let op = Operation::from_raw(op).ok_or(EINVAL)?;
    let (actor, slot) = crate::process::current_workspace().ok_or(EACCES)?;
    if op == Operation::Admit {
        if path | path_len | a | b | c != 0 { return Err(EINVAL); }
        slot.admit(actor).map_err(vfs_error_to_errno)?;
        return Ok(0);
    }
    if matches!(op, Operation::MetadataFd | Operation::ChangeModeFd | Operation::ReadFdAt) {
        // path argument carries a process FD, not a pointer; path_len=0.
        if path_len != 0 { return Err(EINVAL); }
        let fd = u32::try_from(path).map_err(|_| EBADF)?;
        let entry = crate::process::get_fd(fd).ok_or(EBADF)?;
        let description = entry.workspace_description.as_ref().ok_or(EBADF)?;
        if op == Operation::ReadFdAt {
            let len = usize::try_from(b).map_err(|_| EINVAL)?;
            if len > MAX_IO || len > MAX_USER_COPY || c > i64::MAX as u64 { return Err(EINVAL); }
            validate_user_mapping(a, len, true)?;
            let mut bytes = Vec::new();
            bytes.try_reserve_exact(len).map_err(|_| ENOMEM)?;
            bytes.resize(len, 0);
            let count = description.read_fd_at(actor, &slot, c, &mut bytes).map_err(vfs_error_to_errno)?;
            copy_buffer_to_user(a as *mut u8, &bytes[..count])?;
            return Ok(count as i64);
        } else if op == Operation::ChangeModeFd {
            if b | c != 0 { return Err(EINVAL); }
            let bits = u16::try_from(a).map_err(|_| EINVAL)?;
            description.chmod(actor, &slot, bits).map_err(vfs_error_to_errno)?;
        } else {
            if b != 32 || c != 1 { return Err(EINVAL); }
            validate_user_mapping(a, 32, true)?;
            let bytes = description.metadata_v1(actor, &slot).map_err(vfs_error_to_errno)?;
            copy_buffer_to_user(a as *mut u8, &bytes)?;
        }
        return Ok(0);
    }
    let path_len = usize::try_from(path_len).map_err(|_| ENAMETOOLONG)?;
    let path = copy_string_from_user_len(path as *const u8, path_len, MAX_RELATIVE_PATH)?;
    match op {
        Operation::Open => {
            if c != 0 { return Err(EINVAL); }
            let flags = u32::try_from(a).map_err(|_| EINVAL)?;
            let mode = u16::try_from(b).map_err(|_| EINVAL)?;
            crate::process::with_current_process_mut(|process|
                process.open_private_workspace_fd(flags, path, mode))
                .ok_or(EACCES)?.map_err(process_error_to_errno)?
                .map(i64::from).map_err(vfs_error_to_errno)
        }
        Operation::Metadata => {
            if b != 32 || c != 1 { return Err(EINVAL); }
            validate_user_mapping(a, 32, true)?;
            let bytes = slot.with(actor, |ws| ws.metadata_v1(actor, &path)).map_err(vfs_error_to_errno)?;
            copy_buffer_to_user(a as *mut u8, &bytes)?;
            Ok(0)
        }
        Operation::ReplaceFile | Operation::PublishFile => {
            if c != 0 { return Err(EINVAL); }
            let len = usize::try_from(b).map_err(|_| ENAMETOOLONG)?;
            let to = copy_string_from_user_len(a as *const u8, len, MAX_RELATIVE_PATH)?;
            slot.with(actor, |ws| if op == Operation::ReplaceFile { ws.replace_file(actor, &path, &to) } else { ws.publish_file(actor, &path, &to) }).map_err(vfs_error_to_errno)?;
            Ok(0)
        }
        Operation::ListDirectory => {
            if c != 1 { return Err(EINVAL); }
            let capacity = usize::try_from(b).map_err(|_| EINVAL)?;
            if capacity == 0 || capacity > DIRECTORY_MAX_RECORDS { return Err(EINVAL); }
            validate_user_mapping(a, capacity * DIRECTORY_RECORD_BYTES, true)?;
            let bytes = slot.with(actor, |ws| ws.directory_snapshot(actor, &path, capacity)).map_err(vfs_error_to_errno)?;
            copy_buffer_to_user(a as *mut u8, &bytes)?;
            Ok((bytes.len() / DIRECTORY_RECORD_BYTES) as i64)
        }
        Operation::UnlinkFile | Operation::RemoveDirectory => {
            if a | b | c != 0 { return Err(EINVAL); }
            slot.with(actor, |ws| if op == Operation::UnlinkFile { ws.unlink_file(actor, &path) } else { ws.remove_directory(actor, &path) }).map_err(vfs_error_to_errno)?;
            Ok(0)
        }
        Operation::Admit | Operation::MetadataFd | Operation::ChangeModeFd | Operation::ReadFdAt => unreachable!("dispatched before path copy"),
        Operation::CreateFile | Operation::CreateDirectory | Operation::ChangeMode | Operation::Access => {
            if b | c != 0 { return Err(EINVAL); }
            let value = u16::try_from(a).map_err(|_| EINVAL)?;
            slot.with(actor, |workspace| match op {
                Operation::CreateFile => workspace.create(actor, &path, FileType::File, value),
                Operation::CreateDirectory => workspace.create(actor, &path, FileType::Directory, value),
                Operation::ChangeMode => workspace.chmod(actor, &path, value),
                Operation::Access => workspace.access(actor, &path, value),
                _ => unreachable!("only scalar workspace operations enter this branch"),
            }).map_err(vfs_error_to_errno)?;
            Ok(0)
        }
        Operation::ReadAt => {
            let len = usize::try_from(b).map_err(|_| EINVAL)?;
            if len > MAX_IO || len > MAX_USER_COPY { return Err(EINVAL); }
            validate_user_mapping(a, len, true)?;
            let mut bytes = Vec::new();
            bytes.try_reserve_exact(len).map_err(|_| ENOMEM)?;
            bytes.resize(len, 0);
            let count = slot.with(actor, |workspace|
                workspace.read_at(actor, &path, c, &mut bytes)).map_err(vfs_error_to_errno)?;
            // No workspace or process lock spans the checked output copy.
            copy_buffer_to_user(a as *mut u8, &bytes[..count])?;
            Ok(count as i64)
        }
        Operation::WriteAt => {
            let len = usize::try_from(b).map_err(|_| EINVAL)?;
            if len > MAX_IO || len > MAX_USER_COPY { return Err(EINVAL); }
            let bytes = copy_buffer_from_user(a as *const u8, len)?;
            let count = slot.with(actor, |workspace|
                workspace.write_at(actor, &path, c, &bytes)).map_err(vfs_error_to_errno)?;
            Ok(count as i64)
        }
    }
}

pub(super) fn dispatch(op: u64, path: u64, path_len: u64, a: u64, b: u64, c: u64) -> i64 {
    dispatch_checked(op, path, path_len, a, b, c).unwrap_or_else(|error| error)
}


pub(super) fn fd_read(entry: &crate::process::FdEntry, buf: *mut u8, count: usize) -> i64 {
    let Some((actor, slot)) = crate::process::current_workspace() else { return EACCES; };
    let Some(description) = &entry.workspace_description else { return EBADF; };
    if let Err(error) = validate_user_mapping(buf as u64, count, true) { return error; }
    let mut bytes = Vec::new();
    if bytes.try_reserve_exact(count).is_err() { return ENOMEM; }
    bytes.resize(count, 0);
    match description.read(actor, &slot, &mut bytes).map_err(vfs_error_to_errno) {
        Ok(n) => copy_buffer_to_user(buf, &bytes[..n]).map(|_| n as i64).unwrap_or_else(|e| e),
        Err(error) => error,
    }
}

pub(super) fn fd_write(entry: &crate::process::FdEntry, bytes: &[u8]) -> i64 {
    let Some((actor, slot)) = crate::process::current_workspace() else { return EACCES; };
    let Some(description) = &entry.workspace_description else { return EBADF; };
    description.write(actor, &slot, bytes).map(|n| n as i64).map_err(vfs_error_to_errno).unwrap_or_else(|e| e)
}

pub(super) fn fd_seek(entry: &crate::process::FdEntry, offset: i64, whence: u32) -> i64 {
    let Some((actor, slot)) = crate::process::current_workspace() else { return EACCES; };
    let Some(description) = &entry.workspace_description else { return EBADF; };
    description.seek(actor, &slot, offset, whence).map(|n| n as i64).map_err(vfs_error_to_errno).unwrap_or_else(|e| e)
}
