//! Bounded CPU-owned receive queue for copied Ethernet frames.

use super::dma::DmaRegion;
use dunit_packet_abi::MAX_FRAME_LEN;

struct Frame {
    bytes: [u8; MAX_FRAME_LEN],
    length: usize,
}

pub(super) struct RxQueue {
    backing: DmaRegion,
    capacity: usize,
    head: usize,
    len: usize,
}

impl RxQueue {
    pub(super) fn allocate(capacity: usize) -> Option<Self> {
        let bytes = core::mem::size_of::<Frame>().checked_mul(capacity)?;
        Some(Self {
            backing: DmaRegion::allocate(bytes)?,
            capacity,
            head: 0,
            len: 0,
        })
    }

    pub(super) fn next_buffer(&mut self) -> Option<&mut [u8; MAX_FRAME_LEN]> {
        if self.len == self.capacity {
            return None;
        }
        let slot = (self.head + self.len) % self.capacity;
        // The page-aligned zeroed backing is owned by this queue throughout
        // its lifetime and never appears in a hardware descriptor.
        let frame = unsafe { &mut *(self.backing.virtual_address() as *mut Frame).add(slot) };
        Some(&mut frame.bytes)
    }

    pub(super) fn commit(&mut self, length: usize) {
        assert!(self.len < self.capacity && length <= MAX_FRAME_LEN);
        let slot = (self.head + self.len) % self.capacity;
        unsafe { (*(self.backing.virtual_address() as *mut Frame).add(slot)).length = length };
        self.len += 1;
    }

    pub(super) fn get(&self, index: usize) -> Option<&[u8]> {
        if index >= self.len {
            return None;
        }
        let slot = (self.head + index) % self.capacity;
        let frame = unsafe { &*(self.backing.virtual_address() as *const Frame).add(slot) };
        Some(&frame.bytes[..frame.length])
    }

    pub(super) fn consume(&mut self, count: usize) {
        assert!(count <= self.len);
        self.head = (self.head + count) % self.capacity;
        self.len -= count;
    }
}
