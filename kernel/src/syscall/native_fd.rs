//! Native descriptor control and wait-queue-backed readiness. POSIX encodings
//! belong in the musl adapter; these records and flags are Dunit contracts.
use super::*;

use crate::native_fd_control::{DescriptorControl, READ, APPEND, CREATE_PIPE};
use crate::native_poll::{POLL_READ, POLL_WRITE, POLL_HUP, POLL_ERROR, POLL_INVALID};

/// Commands: 0 get descriptor flags, 1 set descriptor flags, 2 get status,
/// 3 set APPEND/NONBLOCK, 4 duplicate from minimum, 5 duplicate with CLOEXEC,
/// 6 atomic pipe creation (fd=flags, arg=pointer to two u32 descriptors).
pub(super) fn fcntl(fd: u32, command: u32, arg: u64) -> i64 {
    if command == CREATE_PIPE {
        return sys_pipe(arg as *mut u32, fd);
    }
    let entry = match crate::process::get_fd(fd) {
        Some(entry) => entry,
        None => return EBADF,
    };
    let control = match DescriptorControl::decode(command, arg) {
        Ok(control) => control,
        Err(error) => return error,
    };
    match control {
        DescriptorControl::GetFlags => i64::from(entry.cloexec),
        DescriptorControl::SetCloexec(value) => {
            crate::process::with_current_process_mut(|process| process.set_cloexec(fd, value))
                .ok_or(EINVAL)
                .and_then(|result| result.map_err(process_error_to_errno))
                .map(|_| 0)
                .unwrap_or_else(|error| error)
        }
        DescriptorControl::GetStatus => entry.status() as i64,
        DescriptorControl::SetStatus(update) => {
            if entry.target.owner_bound() && !update.nonblocking() {
                return EOPNOTSUPP;
            }
            let status = update.apply(entry.status());
            if let crate::process::FdTarget::Vfs(vfs_fd) = entry.target {
                if let Err(error) = crate::fs::vfs::get_vfs().ok_or(EIO).and_then(|mut vfs| {
                    vfs.set_append(vfs_fd, status & APPEND != 0)
                        .map_err(vfs_error_to_errno)
                }) {
                    return error;
                }
            } else if status & APPEND != 0 {
                return EOPNOTSUPP;
            }
            entry.set_status(status);
            0
        }
        DescriptorControl::Duplicate { minimum, cloexec } => {
            crate::process::with_current_process_mut(|process| {
                process.duplicate_from(fd, minimum, cloexec)
            })
            .ok_or(EINVAL)
            .and_then(|result| result.map_err(process_error_to_errno))
            .map(|fd| fd as i64)
            .unwrap_or_else(|error| error)
        }
    }
}

fn readiness(fd: i32, events: u16) -> u16 {
    if fd < 0 {
        return 0;
    }
    let Some(entry) = crate::process::get_fd(fd as u32) else {
        return POLL_INVALID;
    };
    readiness_for(&entry, events)
}

pub(crate) fn readiness_for(entry: &crate::process::FdEntry, events: u16) -> u16 {
    let mut result = 0;
    use crate::process::FdTarget;
    match entry.target {
        FdTarget::Vfs(_) => result |= events & (POLL_READ | POLL_WRITE),
        FdTarget::Stdout | FdTarget::Stderr => {
            let readiness = entry
                .terminal
                .as_ref()
                .and_then(|endpoint| crate::pty::slave_output_readiness(endpoint));
            match readiness {
                Some((writable, closed)) => {
                    if writable {
                        result |= events & POLL_WRITE;
                    }
                    if closed {
                        result |= POLL_ERROR | POLL_HUP;
                    }
                }
                None => result |= events & POLL_WRITE,
            }
        }
        FdTarget::Stdin => {
            if crate::process::with_current_process(|_| ()).is_some() {
                if let Some((readable, closed)) = entry
                    .terminal
                    .as_ref()
                    .and_then(|endpoint| crate::pty::slave_readiness(endpoint))
                {
                    if readable {
                        result |= events & POLL_READ;
                    }
                    if closed {
                        result |= POLL_HUP;
                    }
                } else if crate::process::terminal_input_ready() {
                    result |= events & POLL_READ;
                } else {
                    let _ = crate::process::request_terminal_stdin_for_current();
                }
            }
        }
        target @ (FdTarget::NetSocket { .. } | FdTarget::NetService { .. }) => {
            result |= net_socket::readiness(target) & (events | POLL_HUP | POLL_ERROR);
        }
        FdTarget::Packet { generation, access } => {
            let ready = crate::drivers::net::packet::ready(generation) as u16;
            result |= ready & ((events & access as u16) | POLL_HUP | POLL_ERROR);
        }
        FdTarget::SealedBuffer => result |= POLL_ERROR,
        FdTarget::LocalPacket => {
            if let Some(endpoint) = &entry.local_packet {
                let (readable, writable, closed) = endpoint.readiness();
                if readable { result |= events & POLL_READ; }
                if writable { result |= events & POLL_WRITE; }
                if closed { result |= POLL_HUP; }
            } else { result |= POLL_INVALID; }
        }
        FdTarget::Pipe { id, write } => {
            let (ready, closed) = crate::pipe::readiness(id, write);
            if ready {
                result |= events & if write { POLL_WRITE } else { POLL_READ };
            }
            if closed {
                result |= if write { POLL_ERROR } else { POLL_HUP };
            }
        }
        FdTarget::WaitSet { id } => {
            if crate::wait_set::has_ready_hint(id) {
                result |= events & POLL_READ;
            }
        }
        FdTarget::DisplayFence { seq } => {
            if crate::drivers::display::fence_completed(seq) {
                result |= events & POLL_READ;
            }
        }
    }
    result
}

/// Array records: {fd:i32, requested:u16, returned:u16}, all little-endian.
/// deadline_ns: 0=snapshot, MAX=infinite; otherwise absolute MONOTONIC ns.
pub(super) fn poll(records: *mut u8, count: usize, deadline_ns: u64) -> i64 {
    use crate::native_poll::{self, Request, Rows};
    let request = match Request::validate(count) {
        Ok(request) => request,
        Err(error) => return error,
    };
    if let Err(error) = validate_user_mapping(records as u64, request.length(), true) {
        return error;
    }
    let data = match copy_buffer_from_user(records, request.length()) {
        Ok(data) => data,
        Err(error) => return error,
    };
    // Reject the complete owned request before probing readiness. Neither input
    // allocation nor parsing needs to exclude interrupts. A checkpoint before
    // the first probe closes every producer gap through atomic registration.
    let mut rows = match Rows::validate(request, data) {
        Ok(rows) => rows,
        Err(error) => return error,
    };
    let checkpoint = crate::process::wait_checkpoint();
    let ready = rows.evaluate(|_, fd, events| readiness(fd as i32, events));
    if native_poll::complete(ready, deadline_ns, crate::clock::monotonic_ns) {
        return match copy_buffer_to_user(records, rows.bytes()) {
            Ok(()) => ready as i64,
            Err(error) => error,
        };
    }
    match crate::process::poll_block_current(deadline_ns, checkpoint) {
        Ok(()) => USER_CONTEXT_RETURN_MAGIC,
        Err(error) => process_error_to_errno(error),
    }
}

/// File-backed `mmap` (`MAP_SHARED` read-only and `MAP_PRIVATE` with optional `MAP_FIXED`).
/// Read-only mappings backed by a cacheable VFS file use demand-paged shared
/// physical frames (`page_cache`); writable `MAP_PRIVATE` falls back to private
/// snapshot allocation (and `mprotect(PROT_WRITE)` on lazy `MAP_PRIVATE` CoW-breaks).
pub(super) fn map_file(
    addr: usize,
    length: usize,
    prot: u32,
    flags: u32,
    fd: i64,
    offset: u64,
) -> i64 {
    const MAP_SHARED: u32 = 1;
    const MAP_PRIVATE: u32 = 2;
    const MAP_FIXED: u32 = 16;
    const PROT_WRITE: u32 = 2;
    const PROT_EXEC: u32 = 4;
    let share = flags & !MAP_FIXED;
    if (share != MAP_PRIVATE && share != MAP_SHARED) || offset & 4095 != 0 || offset > i64::MAX as u64 {
        return EINVAL;
    }
    let shared = share == MAP_SHARED;
    if shared && (prot & PROT_WRITE) != 0 {
        return EACCES;
    }
    let fixed = flags & MAP_FIXED != 0;
    if fixed && addr == 0 {
        return EINVAL;
    }
    if fd < 0 || fd >= crate::process::MAX_PROCESS_FD as i64 {
        return EBADF;
    }
    let entry = match crate::process::get_fd(fd as u32) {
        Some(entry) => entry,
        None => return EBADF,
    };
    if entry.status() & READ == 0 {
        return EACCES;
    }
    if entry.target == crate::process::FdTarget::SealedBuffer {
        let Some(buffer) = entry.sealed_buffer.as_deref() else { return EBADF; };
        if flags != MAP_SHARED || addr != 0 || offset != 0 || prot != 1 || length != buffer.len() {
            return EINVAL;
        }
        return crate::process::with_current_process_mut(|p| p.map_sealed_buffer(buffer))
            .ok_or(EINVAL)
            .and_then(|result| result.map_err(process_error_to_errno))
            .map(|mapped| mapped as i64)
            .unwrap_or_else(|error| error);
    }
    let vfs_fd = match entry.target {
        crate::process::FdTarget::Vfs(fd) => fd,
        _ => return EOPNOTSUPP,
    };
    let file = match crate::fs::vfs::pin_file(vfs_fd) {
        Ok(file) => file,
        Err(error) => return vfs_error_to_errno(error),
    };
    let (stat, cache_key) = match file.mapping_info() {
        Ok(info) => info,
        Err(error) => return vfs_error_to_errno(error),
    };
    if stat.file_type != crate::fs::vfs::FileType::File {
        return EISDIR;
    }
    if offset > stat.size as u64 {
        return EINVAL;
    }

    if (prot & PROT_WRITE) == 0 {
        if let Some((backend_ptr, file_id)) = cache_key {
            let retained = crate::fs::vfs::get_vfs()
                .ok_or(EIO)
                .and_then(|mut vfs| vfs.retain(vfs_fd).map_err(vfs_error_to_errno));
            if let Err(error) = retained {
                return error;
            }
            return crate::process::map_current_lazy_file(
                addr,
                length,
                vfs_fd,
                offset,
                stat.size as u64,
                backend_ptr,
                file_id,
                prot & PROT_EXEC != 0,
                prot != 0,
                shared,
                fixed,
            )
            .map(|mapped| mapped as i64)
            .unwrap_or_else(process_error_to_errno);
        } else if shared {
            return EOPNOTSUPP;
        }
    }

    let rounded_length = match length.checked_add(4095) {
        Some(size) => size & !4095,
        None => return EINVAL,
    };
    let (mapped, retired) = match crate::process::with_current_process_mut(|process| {
        let m = process.map_anonymous_with_options(addr, length, true, false, false, true, fixed);
        let r = process.take_retired_lazy();
        (m, r)
    }) {
        Some((Ok(mapped), retired)) => (mapped, retired),
        Some((Err(error), retired)) => {
            drop(retired);
            return process_error_to_errno(error);
        }
        None => return EINVAL,
    };
    drop(retired);
    let result = (|| -> Result<(), i64> {
        let available = (stat.size as u64 - offset).min(length as u64) as usize;
        let mut done = 0;
        let mut scratch = alloc::vec![0u8; available.min(16 * 1024)];
        while done < available {
            let want = scratch.len().min(available - done);
            let read = file.read_at(offset + done as u64, &mut scratch[..want])
                .map_err(vfs_error_to_errno)?;
            if read == 0 {
                break;
            }
            copy_buffer_to_user((mapped + done) as *mut u8, &scratch[..read])?;
            done += read;
        }
        crate::process::with_current_process_mut(|process| {
            process.protect_range(
                mapped,
                rounded_length,
                prot & PROT_WRITE != 0,
                prot & PROT_EXEC != 0,
                prot != 0,
            )
        })
        .ok_or(EINVAL)?
        .map_err(process_error_to_errno)?;
        Ok(())
    })();
    match result {
        Ok(()) => mapped as i64,
        Err(error) => {
            let _ = crate::process::unmap_current_range(mapped, rounded_length);
            error
        }
    }
}
