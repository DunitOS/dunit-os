//! Shared scanout bookkeeping. Only the backend knows when a device has
//! stopped reading a buffer. It must confirm that before retiring a pin.
use super::{DisplayError, PhysicalAddress};

const SLOTS: usize = 3;
const PAGE: usize = 4096;

#[derive(Clone, Copy, Default)]
pub(super) struct SharedSlot {
    pub resource_id: u32,
    pub shared_id: u64,
    pub width: u32,
    pub height: u32,
}

/// Oldest first. Moving an entry never transfers ownership out of this table.
#[derive(Default)]
pub(super) struct ScanoutSlots {
    entries: [SharedSlot; SLOTS],
    len: usize,
}

impl ScanoutSlots {
    pub fn is_empty(&self) -> bool { self.len == 0 }
    pub fn is_full(&self) -> bool { self.len == SLOTS }

    pub fn promote(&mut self, shared_id: u64, width: u32, height: u32) -> Option<u32> {
        let used = &mut self.entries[..self.len];
        let index = used.iter().position(|s|
            (s.shared_id, s.width, s.height) == (shared_id, width, height))?;
        used[index..].rotate_left(1);
        Some(used.last()?.resource_id)
    }

    pub fn attach(&mut self, slot: SharedSlot) {
        self.entries[self.len] = slot;
        self.len += 1;
    }

    pub fn oldest(&self) -> Option<SharedSlot> {
        self.entries[..self.len].first().copied()
    }

    pub fn retire_oldest(&mut self) -> u64 {
        let id = self.entries[0].shared_id;
        self.entries[..self.len].rotate_left(1);
        self.len -= 1;
        id
    }

    pub fn cancel_attach(&mut self) {
        self.len -= 1;
    }

    #[cfg(test)]
    pub fn entries(&mut self) -> &mut [SharedSlot] { &mut self.entries[..self.len] }
}

// One eviction followed by a failed submission and a confirmed device reset
// can release the evicted pin AND a full set of resident pins. Drop them only
// after leaving the display locks. Do not deduplicate separate pin references.
#[derive(Default, Debug)]
pub(super) struct RetiredPins {
    ids: [u64; SLOTS + 1],
    len: usize,
}

impl RetiredPins {
    pub fn push(&mut self, id: u64) {
        self.ids[self.len] = id;
        self.len += 1;
    }
    pub fn extend(&mut self, other: Self) {
        for &id in other.as_slice() { self.push(id); }
    }
    pub fn as_slice(&self) -> &[u64] { &self.ids[..self.len] }
    pub fn is_empty(&self) -> bool { self.len == 0 }
}

/// Do not alias a live object or a reserved ID when the namespace runs out.
pub(super) fn allocate_id(next: &mut u32) -> Result<u32, DisplayError> {
    let id = *next;
    *next = id.checked_add(1).ok_or(DisplayError::Unavailable)?;
    Ok(id)
}

pub(super) fn xrgb_bytes(width: u32, height: u32, pages: usize) -> Result<usize, DisplayError> {
    (width as usize).checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4))
        .filter(|&bytes| bytes != 0 && bytes.div_ceil(PAGE) <= pages)
        .ok_or(DisplayError::InvalidMode)
}

/// Emit only the visible bytes of the frame. The destination is private
/// scratch until this returns Ok. Backends supply device-visible addresses
/// (the current identity DMA mapping on VirtIO); never accept client addresses.
pub(super) fn dma_runs(
    pages: &[PhysicalAddress], mut bytes: usize, capacity: usize,
    mut emit: impl FnMut(usize, u64, u32),
) -> Result<usize, DisplayError> {
    if bytes == 0 || bytes.div_ceil(PAGE) > pages.len() || capacity == 0 {
        return Err(DisplayError::InvalidMode);
    }
    let mut count = 0;
    let mut start = 0u64;
    let mut length = 0u32;
    for page in pages {
        if bytes == 0 { break; }
        let addr = page.as_usize() as u64;
        let chunk = bytes.min(PAGE) as u32;
        if addr % PAGE as u64 != 0 || addr.checked_add(u64::from(chunk)).is_none() {
            return Err(DisplayError::InvalidMode);
        }
        if length != 0 && (start + u64::from(length) != addr || length.checked_add(chunk).is_none()) {
            emit(count, start, length);
            count += 1;
            if count == capacity { return Err(DisplayError::InvalidMode); }
            length = 0;
        }
        if length == 0 { start = addr; }
        length += chunk;
        bytes -= chunk as usize;
    }
    emit(count, start, length);
    Ok(count + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_dma_extent_with_hole_and_unused_tail() {
        let pages = [0x1000, 0x2000, 0x6000, 0x9000].map(PhysicalAddress::from_usize);
        let mut runs = [(0, 0); 2];
        assert_eq!(dma_runs(&pages, 8196, 2, |i, a, l| runs[i] = (a, l)), Ok(2));
        assert_eq!(runs, [(0x1000, 8192), (0x6000, 4)]);
        assert_eq!(dma_runs(&pages, 8196, 1, |i, _, _| assert_eq!(i, 0)), Err(DisplayError::InvalidMode));
    }

    #[test]
    fn invalid_geometry_and_dma_rejected() {
        for (w, h, n) in [(0, 1, 1), (1025, 1, 1), (u32::MAX, u32::MAX, usize::MAX)] {
            assert_eq!(xrgb_bytes(w, h, n), Err(DisplayError::InvalidMode));
        }
        for (addr, size) in [(1, 4), (usize::MAX - 4095, 4096), (0x1000, 4097), (0x1000, 0)] {
            assert_eq!(dma_runs(&[PhysicalAddress::from_usize(addr)], size, 1, |_,_,_| panic!()),
                       Err(DisplayError::InvalidMode));
        }
    }

    #[test]
    fn eviction_then_reset_releases_every_pin_once() {
        let mut slots = ScanoutSlots::default();
        for n in 1..=3 {
            slots.attach(SharedSlot { shared_id: n, resource_id: n as u32 + 1, width: 10, height: 20 });
        }
        assert!(slots.is_full());
        assert_eq!(slots.promote(1, 20, 10), None);
        assert_eq!(slots.promote(1, 10, 20), Some(2));
        let mut retired = RetiredPins::default();
        retired.push(slots.retire_oldest());
        slots.attach(SharedSlot { shared_id: 4, resource_id: 5, width: 10, height: 20 });
        let mut reset = RetiredPins::default();
        while !slots.is_empty() { reset.push(slots.retire_oldest()); }
        retired.extend(reset);
        assert_eq!(retired.as_slice(), [2, 3, 1, 4]);
    }
}
