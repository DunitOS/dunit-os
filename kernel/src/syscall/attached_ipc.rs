//! Atomic capability delivery with kernel-authenticated attachment provenance.
use super::*;
pub(super) fn send(
    target: u64,
    handle: u64,
    rights: u64,
    message: u64,
    len: u64,
    offset: u64,
) -> i64 {
    if target == 0
        || target > u32::MAX as u64
        || handle > u32::MAX as u64
        || rights > u32::MAX as u64
        || rights as u32 & !crate::handle::RIGHTS_ALL != 0
    {
        return EINVAL;
    }
    if len == 0 || len > crate::ipc::MAX_MESSAGE_SIZE as u64 {
        return EMSGSIZE;
    }
    if offset % 4 != 0 || offset.checked_add(4).is_none_or(|end| end > len) {
        return EINVAL;
    }
    let mut bytes = match copy_buffer_from_user(message as *const u8, len as usize) {
        Ok(b) => b,
        Err(e) => return e,
    };
    let target = crate::process::ProcessId(target);
    // Only capability duplication, target validation, insertion and publication
    // form the IRQ-excluded transaction. Input copying/allocation precedes it;
    // notification and buffer retirement follow it. The packet is at most 256
    // bytes; handle-table/queue allocator latency is a separate remaining gate.
    let result = {
        let _irq = crate::sync::InterruptGuard::new();
        match crate::process::with_process_mut(target, |p| Ok(p.ipc_handles_enabled)) {
            Ok(true) => {}
            Ok(false) => return EOPNOTSUPP,
            Err(_) => return ENOENT,
        }
        let sender = match crate::process::with_current_process(|p| p.pid) {
            Some(value) => value,
            None => return EINVAL,
        };
        let object = match crate::process::with_current_process_mut(
            |process| -> Result<crate::handle::HandleObject, i64> {
                let held = process
                    .handle_rights(handle as u32)
                    .map_err(handle_error_to_errno)?;
                if held & crate::handle::RIGHT_TRANSFER == 0 {
                    return Err(EACCES);
                }
                let duplicate = process
                    .handle_dup(handle as u32, rights as u32 | crate::handle::RIGHT_TRANSFER)
                    .map_err(handle_error_to_errno)?;
                match process.handle_take_for_transfer(duplicate) {
                    Ok((object, _)) => Ok(object),
                    Err(error) => {
                        let closed = process.handle_close(duplicate);
                        debug_assert!(!matches!(closed, Ok(Some(_))), "display handles cannot be duplicated");
                        Err(handle_error_to_errno(error))
                    }
                }
            },
        ) {
            Some(Ok(object)) => object,
            Some(Err(error)) => return error,
            None => return EINVAL,
        };
        // Target handle insertion and queue publication share the target task
        // scope. The IPC guard ends before rollback or readiness notification.
        crate::process::with_process_mut(target, |process| {
            if !process.ipc_handles_enabled {
                return Ok(Err(EOPNOTSUPP));
            }
            if matches!(
                process.state,
                crate::process::ProcessState::Dead | crate::process::ProcessState::Reaped
            ) {
                return Ok(Err(ENOENT));
            }
            let received = process.handle_receive(object, rights as u32);
            bytes[offset as usize..offset as usize + 4].copy_from_slice(&received.to_le_bytes());
            match crate::ipc::send_attached(sender, process, &bytes, received) {
                Ok(()) => Ok(Ok(len as i64)),
                Err(error) => {
                    let closed = process.handle_close(received);
                    debug_assert!(!matches!(closed, Ok(Some(_))), "display handles cannot be transferred");
                    Ok(Err(ipc_error_to_errno(error)))
                }
            }
        })
    };
    match result {
        Ok(Ok(len)) => {
            crate::process::wake_ipc_waiters(target);
            len
        }
        Ok(Err(error)) => error,
        Err(error) => process_error_to_errno(error),
    }
}
pub(super) fn receive(message: u64, len: u64, sender: u64, handle: u64) -> i64 {
    if len == 0 || len > crate::ipc::MAX_MESSAGE_SIZE as u64 {
        return EMSGSIZE;
    }
    // Keep all destination preflights, copyouts and FIFO consumption together.
    // Splitting these would let a sibling invalidate a later output after an
    // earlier output was written. This bounded transaction copies <=264 bytes;
    // each copyout still pins and validates its entire mapping before writing.
    let _irq = crate::sync::InterruptGuard::new();
    for (pointer, size) in [(message, len as usize), (sender, 4), (handle, 4)] {
        if let Err(e) = validate_user_mapping(pointer, size, true) {
            return e;
        }
    }
    // Opt in only after every destination has been validated. Even EAGAIN
    // establishes support, allowing peers to send before the next poll.
    let pid = match crate::process::with_current_process_mut(|p| {
        p.ipc_handles_enabled = true;
        p.pid
    }) {
        Some(value) => value,
        None => return EINVAL,
    };
    let packet = match crate::ipc::peek_attached(pid) {
        Ok(p) => p,
        Err(e) => return ipc_error_to_errno(e),
    };
    if packet.len > len as usize {
        return EMSGSIZE;
    }
    if !packet.fd_attachments.is_empty() {
        return EOPNOTSUPP;
    }
    for (pointer, data) in [
        (message, &packet.data[..packet.len]),
        (sender, &(packet.sender.0 as u32).to_le_bytes()),
        (handle, &packet.attachment.to_le_bytes()),
    ] {
        if let Err(e) = copy_buffer_to_user(pointer as *mut u8, data) {
            return e;
        }
    }
    match crate::ipc::consume_attached(pid, &packet) {
        Ok(()) => packet.len as i64,
        Err(e) => ipc_error_to_errno(e),
    }
}

const MAX_TRANSFER_FDS: usize = 8;
const IPC_FD_CLOEXEC: u64 = 1;

pub(super) fn send_fds(
    target: u64,
    fds_ptr: u64,
    fd_count: u64,
    message: u64,
    len: u64,
    flags: u64,
) -> i64 {
    if target == 0
        || target > u32::MAX as u64
        || flags != 0
        || fd_count as usize > MAX_TRANSFER_FDS
    {
        return EINVAL;
    }
    if len == 0 || len > crate::ipc::MAX_MESSAGE_SIZE as u64 {
        return EMSGSIZE;
    }
    let count = fd_count as usize;
    let fd_bytes = if count == 0 {
        Vec::new()
    } else {
        match copy_buffer_from_user(fds_ptr as *const u8, count * 4) {
            Ok(b) => b,
            Err(e) => return e,
        }
    };
    let mut fds = Vec::with_capacity(count);
    for chunk in fd_bytes.chunks_exact(4) {
        fds.push(u32::from_le_bytes(chunk.try_into().unwrap()));
    }
    let data = match copy_buffer_from_user(message as *const u8, len as usize) {
        Ok(b) => b,
        Err(e) => return e,
    };

    let (sender, snapshots) = match crate::process::with_current_process(
        |process| -> Result<(crate::process::ProcessId, Vec<crate::ipc::TransferredFd>), i64> {
            let mut items = Vec::with_capacity(fds.len());
            for &fd in &fds {
                let entry = process.get_fd(fd).ok_or(EBADF)?;
                if entry.target.owner_bound() {
                    return Err(EOPNOTSUPP);
                }
                items.push(crate::ipc::TransferredFd {
                    target: entry.target,
                    status: entry.status_arc(),
                    terminal: entry.terminal.clone(),
                });
            }
            Ok((process.pid, items))
        },
    ) {
        Some(Ok(res)) => res,
        Some(Err(e)) => return e,
        None => return EINVAL,
    };

    let mut retained = Vec::with_capacity(snapshots.len());
    for item in snapshots {
        match item.target {
            crate::process::FdTarget::Vfs(vfs_fd) => {
                let ok = crate::fs::vfs::get_vfs()
                    .and_then(|mut vfs| vfs.retain(vfs_fd).ok())
                    .is_some();
                if !ok {
                    crate::ipc::release_transferred_fds(retained);
                    return EBADF;
                }
            }
            crate::process::FdTarget::Pipe { id, write } => {
                crate::pipe::retain(id, write);
            }
            _ => {}
        }
        retained.push(item);
    }

    let target_pid = crate::process::ProcessId(target);
    let mut retained_opt = Some(retained);
    let result = {
        let _irq = crate::sync::InterruptGuard::new();
        match crate::process::with_process_mut(target_pid, |process| {
            let items = retained_opt.take().unwrap_or_default();
            match crate::ipc::send_fd_attached(sender, process, &data, items) {
                Ok(()) => Ok(Ok(len as i64)),
                Err((error, returned)) => {
                    retained_opt = Some(returned);
                    Ok(Err(ipc_error_to_errno(error)))
                }
            }
        }) {
            Ok(Ok(n)) => Ok(n),
            Ok(Err(e)) => Err(e),
            Err(error) => Err(process_error_to_errno(error)),
        }
    };
    if let Some(leftover) = retained_opt.take() {
        crate::ipc::release_transferred_fds(leftover);
    }
    match result {
        Ok(n) => {
            crate::process::wake_ipc_waiters(target_pid);
            n
        }
        Err(e) => e,
    }
}

pub(super) fn receive_fds(
    message: u64,
    len: u64,
    sender: u64,
    fds_out: u64,
    fd_count_inout: u64,
    flags: u64,
) -> i64 {
    if flags & !IPC_FD_CLOEXEC != 0 {
        return EINVAL;
    }
    if len == 0 || len > crate::ipc::MAX_MESSAGE_SIZE as u64 {
        return EMSGSIZE;
    }
    let cap_bytes = match copy_buffer_from_user(fd_count_inout as *const u8, 4) {
        Ok(b) => b,
        Err(e) => return e,
    };
    let fd_cap = u32::from_le_bytes(cap_bytes.try_into().unwrap()) as usize;
    if let Err(e) = validate_user_mapping(message, len as usize, true) {
        return e;
    }
    if let Err(e) = validate_user_mapping(sender, 4, true) {
        return e;
    }
    if let Err(e) = validate_user_mapping(fd_count_inout, 4, true) {
        return e;
    }
    if fd_cap > 0 {
        if let Err(e) = validate_user_mapping(fds_out, fd_cap.min(MAX_TRANSFER_FDS) * 4, true) {
            return e;
        }
    }

    let cloexec = (flags & IPC_FD_CLOEXEC) != 0;
    let mut installed_fds = Vec::new();
    let mut extra_vfs_closes = Vec::new();
    let packet_len = {
        let _irq = crate::sync::InterruptGuard::new();
        let pid = match crate::process::with_current_process(|p| p.pid) {
            Some(p) => p,
            None => return EINVAL,
        };
        let packet = match crate::ipc::peek_attached(pid) {
            Ok(p) => p,
            Err(e) => return ipc_error_to_errno(e),
        };
        if packet.attachment != 0 {
            return EOPNOTSUPP;
        }
        if packet.len > len as usize || packet.fd_attachments.len() > fd_cap {
            return EMSGSIZE;
        }
        let att_count = packet.fd_attachments.len();
        if att_count > 0 {
            if let Err(e) = validate_user_mapping(fds_out, att_count * 4, true) {
                return e;
            }
            let install_res = crate::process::with_current_process_mut(|process| {
                for item in &packet.fd_attachments {
                    let entry = crate::process::FdEntry::from_transferred(
                        item.target,
                        item.status.clone(),
                        item.terminal.clone(),
                        cloexec,
                    );
                    match process.install_transferred_fd(entry) {
                        Ok((fd, extra)) => {
                            installed_fds.push(fd);
                            if let Some(vfs_fd) = extra {
                                extra_vfs_closes.push(vfs_fd);
                            }
                        }
                        Err(err) => {
                            for &fd in &installed_fds {
                                process.rollback_transferred_fd(fd);
                            }
                            return Err(process_error_to_errno(err));
                        }
                    }
                }
                Ok(())
            });
            match install_res {
                Some(Ok(())) => {}
                Some(Err(e)) => return e,
                None => return EINVAL,
            }
        }

        let mut fd_out_bytes = Vec::with_capacity(att_count * 4);
        for &fd in &installed_fds {
            fd_out_bytes.extend_from_slice(&fd.to_le_bytes());
        }
        let copy_ok = copy_buffer_to_user(message as *mut u8, &packet.data[..packet.len])
            .and_then(|()| copy_buffer_to_user(sender as *mut u8, &(packet.sender.0 as u32).to_le_bytes()))
            .and_then(|()| copy_buffer_to_user(fd_count_inout as *mut u8, &(att_count as u32).to_le_bytes()))
            .and_then(|()| {
                if att_count > 0 {
                    copy_buffer_to_user(fds_out as *mut u8, &fd_out_bytes)
                } else {
                    Ok(())
                }
            });
        if let Err(e) = copy_ok {
            if !installed_fds.is_empty() {
                crate::process::with_current_process_mut(|process| {
                    for &fd in &installed_fds {
                        process.rollback_transferred_fd(fd);
                    }
                });
            }
            return e;
        }
        if let Err(e) = crate::ipc::consume_attached(pid, &packet) {
            if !installed_fds.is_empty() {
                crate::process::with_current_process_mut(|process| {
                    for &fd in &installed_fds {
                        process.rollback_transferred_fd(fd);
                    }
                });
            }
            return ipc_error_to_errno(e);
        }
        packet.len as i64
    };

    for vfs_fd in extra_vfs_closes {
        if let Some(mut vfs) = crate::fs::vfs::get_vfs() {
            let _ = vfs.close(vfs_fd);
        }
    }
    if !installed_fds.is_empty() {
        crate::process::wake_poll_waiters();
    }
    packet_len
}
