//! Native private packet pair, inline I/O and a single typed sealed attachment.
use super::*;

const REQUIRED_FLAGS: u64 = 64 | 128; // NONBLOCK | CLOEXEC

pub(super) fn create(flags: u64, out: u64, reserved: [u64; 4]) -> i64 {
    if flags != REQUIRED_FLAGS || reserved != [0; 4] { return EINVAL; }
    if let Err(e) = validate_user_mapping(out, 8, true) { return e; }
    let [a, b] = match crate::local_packet::create() { Ok(pair) => pair, Err(e) => return e };
    // Both installed descriptors and copyout commit in one task scope; no
    // partially installed endpoint can be discovered by a sibling thread.
    crate::process::with_current_process_mut(|p| {
        user_memory::with_resident_mappings([(out, 8, true)], |[dest]| {
            let first = p.allocate_fd(crate::process::FdEntry::local_packet(a.clone()))
                .map_err(process_error_to_errno)?;
            let second = match p.allocate_fd(crate::process::FdEntry::local_packet(b.clone())) {
                Ok(fd) => fd,
                Err(e) => {
                    let _ = p.drop_fd(first);
                    return Err(process_error_to_errno(e));
                }
            };
            let mut bytes = [0; 8];
            bytes[..4].copy_from_slice(&first.to_le_bytes());
            bytes[4..].copy_from_slice(&second.to_le_bytes());
            dest.copy_from(&bytes);
            Ok(0)
        })
    }).unwrap_or(Err(EINVAL)).unwrap_or_else(|e| e)
}

pub(super) fn read(endpoint: &crate::local_packet::Endpoint, out: *mut u8, count: usize) -> i64 {
    let capacity = count.min(crate::local_packet::MAX_PACKET);
    let result = user_memory::with_mappings([(out as u64, capacity, true)], |[dest]| {
        endpoint.receive(capacity, |packet| {
            for (i, &byte) in packet.iter().enumerate() { dest.write_byte(i, byte); }
        })
    });
    match result {
        Ok(Some(packet)) => {
            let n = packet.len();
            // Retire the owned packet after releasing the address-space pin.
            drop(packet);
            crate::process::wake_poll_waiters();
            n as i64
        }
        Ok(None) => 0,
        Err(e) => e,
    }
}

pub(super) fn write(endpoint: &crate::local_packet::Endpoint, input: *const u8, count: usize) -> i64 {
    if count > crate::local_packet::MAX_PACKET { return EMSGSIZE; }
    let copied = match copy_buffer_from_user(input, count) { Ok(data) => data, Err(e) => return e };
    endpoint.send(copied).map(|n| n as i64).unwrap_or_else(|e| e)
}

/// Take the endpoint and sealed authority in the same current-process scope.
/// Neither a caller-supplied PID nor a registry number is accepted.
fn send_sealed(fd: u32, ptr: u64, len: usize, sealed_fd: u64) -> i64 {
    let Ok(sealed_fd) = u32::try_from(sealed_fd) else { return EBADF; };
    let Some((endpoint, sealed)) = crate::process::with_current_process(|p| {
        if p.is_kernel { return None; }
        let endpoint = p.get_fd(fd)?;
        let sealed = p.get_fd(sealed_fd)?;
        if endpoint.target != crate::process::FdTarget::LocalPacket
            || sealed.target != crate::process::FdTarget::SealedBuffer { return None; }
        Some((endpoint.local_packet.as_ref()?.clone(), sealed.sealed_buffer.as_ref()?.clone()))
    }).flatten() else { return EBADF; };
    let data = match copy_buffer_from_user(ptr as *const u8, len) { Ok(data) => data, Err(e) => return e };
    endpoint.send_sealed(data, sealed).map(|n| n as i64).unwrap_or_else(|e| e)
}

/// The two output ranges must be ordinary, writable and non-overlapping.
/// Prefault outside the task lock; then pin/revalidate BOTH ranges and install
/// a private CLOEXEC/READ descriptor before copying either output. Publication
/// and queue removal are one transaction under task -> mapping -> pair locks.
fn receive_sealed(fd: u32, ptr: u64, len: usize, out_fd: u64) -> i64 {
    let Some(end) = ptr.checked_add(len as u64) else { return EFAULT; };
    let Some(fd_end) = out_fd.checked_add(4) else { return EFAULT; };
    if ptr < fd_end && out_fd < end { return EINVAL; }
    let Some(entry) = crate::process::get_fd(fd) else { return EBADF; };
    if entry.target != crate::process::FdTarget::LocalPacket { return EBADF; }
    let Some(endpoint) = entry.local_packet.as_deref() else { return EBADF; };
    if let Err(e) = validate_user_mapping(ptr, len, true) { return e; }
    if let Err(e) = validate_user_mapping(out_fd, 4, true) { return e; }
    let result = crate::process::with_current_process_mut(|p| {
        if p.is_kernel { return Err(EINVAL); }
        user_memory::with_resident_mappings([(ptr, len, true), (out_fd, 4, true)], |[dest, fd_dest]| {
            endpoint.receive_sealed(len, |packet, sealed| {
                let fd = p.allocate_fd(crate::process::FdEntry::sealed_buffer(sealed.clone()))
                    .map_err(process_error_to_errno)?;
                for (i, &byte) in packet.iter().enumerate() { dest.write_byte(i, byte); }
                fd_dest.copy_from(&fd.to_le_bytes());
                Ok(())
            })
        })
    }).unwrap_or(Err(EINVAL));
    match result {
        Ok(Some(packet)) => {
            let n = packet.data.len();
            drop(packet); // after pair, mapping and task guards have gone
            crate::process::wake_poll_waiters();
            n as i64
        }
        Ok(None) => 0,
        Err(e) => e,
    }
}

/// Only the current process's typed private packet descriptor may be queried
/// or used by the socket facade. Ops 3/4 are explicitly sealed-only and are
/// not available to the generic socket facade or ordinary fd passing.
pub(super) fn operation(op: u64, fd: u64, ptr: u64, len: u64, flags: u64, attachment: u64) -> i64 {
    if flags != 0 || (op <= 2 && attachment != 0) { return EINVAL; }
    if op > 4 { return EOPNOTSUPP; }
    let Ok(fd) = u32::try_from(fd) else { return EBADF; };
    if op == 3 || op == 4 {
        if len == 0 { return EINVAL; }
        if len > crate::local_packet::MAX_PACKET as u64 { return EMSGSIZE; }
        return if op == 3 { send_sealed(fd, ptr, len as usize, attachment) }
               else { receive_sealed(fd, ptr, len as usize, attachment) };
    }
    let Some(entry) = crate::process::get_fd(fd) else { return EBADF; };
    if entry.target != crate::process::FdTarget::LocalPacket { return EBADF; }
    let Some(endpoint) = entry.local_packet.as_deref() else { return EBADF; };
    if op == 0 {
        if len != 32 { return EINVAL; }
        let (readable, writable, closed) = endpoint.readiness();
        let state = u32::from(!closed)
            | (u32::from(readable) << 1)
            | (u32::from(writable) << 2)
            | (u32::from(entry.status() & 64 != 0) << 3)
            | (u32::from(entry.cloexec) << 4);
        let fields = [1u32, 32, 1, crate::local_packet::MAX_PACKET as u32,
            crate::local_packet::QUEUE_LIMIT as u32, state, 0, 0];
        let mut data = [0u8; 32];
        for (i, field) in fields.iter().enumerate() {
            data[i * 4..(i + 1) * 4].copy_from_slice(&field.to_le_bytes());
        }
        return match copy_buffer_to_user(ptr as *mut u8, &data) {
            Ok(()) => 0,
            Err(error) => error,
        };
    }
    if len > crate::local_packet::MAX_PACKET as u64 { return EMSGSIZE; }
    if len == 0 { return 0; }
    if op == 1 { write(endpoint, ptr as *const u8, len as usize) }
    else { read(endpoint, ptr as *mut u8, len as usize) }
}
