//! Versioned self-only snapshot. No caller-supplied identity or memory access.
use super::{copy_buffer_to_user, EINVAL, EIO, EOPNOTSUPP, ESRCH};

const VERSION: u32 = 1;
const SIZE: usize = 40;

pub(super) fn report(out: *mut u8, size: u64, version: u64) -> i64 {
    if size != SIZE as u64 || version != VERSION as u64 {
        return EINVAL;
    }
    let Some(result) = crate::process::with_current_process(|process| {
        let space = process.address_space()?;
        Some(space.resident_user_pages())
    }).flatten() else {
        return ESRCH;
    };
    let Ok(rss) = result else { return EOPNOTSUPP; };
    // Snapshot locks have ended. Encode exact byte counts without wrapping.
    let mut wire = [0u8; SIZE];
    wire[..4].copy_from_slice(&VERSION.to_le_bytes());
    wire[4..8].copy_from_slice(&(SIZE as u32).to_le_bytes());
    let pages = [rss.owned, rss.borrowed, rss.inaccessible, rss.page_tables];
    for (field, pages) in wire[8..].chunks_exact_mut(8).zip(pages) {
        let Some(bytes) = u64::try_from(pages).ok()
            .and_then(|n| n.checked_mul(crate::user_vm::PAGE_SIZE as u64)) else { return EIO; };
        field.copy_from_slice(&bytes.to_le_bytes());
    }
    match copy_buffer_to_user(out, &wire) {
        Ok(()) => 0,
        Err(error) => error,
    }
}
