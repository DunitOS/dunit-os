//! Shared exact private registered local descriptor binding/readiness and
//! output page preflight for Poll and call-scoped WaitSet. No Process/IPC,
//! ambient terminal or socket provider. The supplied Streams is the selected
//! returned/blocked record's actual owner.
use super::{Streams, UserAddressSpace, UserAccess, MAX_CAPTURE, USER_START};
use crate::{descriptor_slots::DescriptorBinding, fs::vfs::{FileSystem, FileType}, native_call::numbers::EFAULT, user_vm::UserBounds};
use dunit_wait_abi::{ERROR, READ, WRITE};

pub(super) fn writable(space: &UserAddressSpace<'_>, output: u64, len: usize) -> Result<(), i64> {
    if len == 0 { return Ok(()); }
    let span = UserBounds::new(USER_START).span(usize::try_from(output).map_err(|_| EFAULT)?, len).ok_or(EFAULT)?;
    if span.pages().any(|page| space.page(page).map(|p| p.1) != Some(UserAccess::ReadWrite)) {
        return Err(EFAULT);
    }
    Ok(())
}

pub(super) fn binding(streams: &Streams, fd: u32) -> Option<u64> {
    streams.slots.get(&fd).map(DescriptorBinding::binding)
}

/// None means the exact bound local descriptor no longer exists. Each ABI
/// decides how to encode that (WaitSet HUP|ERROR, Poll INVALID), never look
/// up a replacement description merely by the reused numeric local slot.
pub(super) fn ready(streams: &mut Streams, fd: u32, requested: u32, identity: u64) -> Option<u32> {
    streams.slots.get_matching(fd, identity)?;
    // Real pinned regular file descriptions. Read at EOF is still
    // nonblocking READ readiness, never consume or move their offset.
    if let Some(file) = streams.input(u64::from(fd)) {
        return Some(match file.stat() {
            Ok(stat) if stat.file_type == FileType::File => requested & READ,
            _ => ERROR,
        });
    }
    // Redirected writable output is an actual private unmounted MemFS
    // handle, not terminal readiness or a synthetic socket/pipe source.
    Some(match streams.writer(u64::from(fd)).and_then(|handle| streams.capture.stat_handle(handle).ok()) {
        Some(stat) if stat.file_type == FileType::File && stat.size < MAX_CAPTURE => requested & WRITE,
        Some(stat) if stat.file_type == FileType::File => if requested & WRITE != 0 { ERROR } else { 0 },
        _ => ERROR,
    })
}
