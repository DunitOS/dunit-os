//! Native private packet pair and descriptor-bound I/O. No new attach API.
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
