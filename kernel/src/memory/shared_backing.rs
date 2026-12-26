//! Shared-frame backing owner, independent of user capability registries or
//! hardware PTE formats. The final strong mapping/device pin owns the frames.
//! A borrower must keep a pin until all of its translations are retired.
extern crate alloc;
use super::{PhysicalAddress, PhysicalMemoryManager};
use alloc::{collections::TryReserveError, vec::Vec};

pub(crate) struct SharedBacking<'a> {
    pool: &'a PhysicalMemoryManager,
    frames: Vec<PhysicalAddress>,
}

impl<'a> SharedBacking<'a> {
    pub(crate) fn empty(pool: &'a PhysicalMemoryManager) -> Self {
        Self {
            pool,
            frames: Vec::new(),
        }
    }
    pub(crate) fn frames(&self) -> &[PhysicalAddress] {
        &self.frames
    }
    pub(crate) fn try_reserve_exact(&mut self, count: usize) -> Result<(), TryReserveError> {
        self.frames.try_reserve_exact(count)
    }
    /// The caller uniquely owns this allocated, unpublished frame from our
    /// pool and has reserved metadata capacity before allocation.
    pub(crate) unsafe fn push_allocated(&mut self, frame: PhysicalAddress) {
        assert!(
            self.frames.len() < self.frames.capacity(),
            "shared frame metadata not reserved"
        );
        self.frames.push(frame);
    }
    #[cfg(target_arch = "aarch64")]
    pub(crate) fn belongs_to(&self, pool: &PhysicalMemoryManager) -> bool {
        core::ptr::eq(self.pool, pool)
    }
}

impl Drop for SharedBacking<'_> {
    fn drop(&mut self) {
        for &frame in &self.frames {
            self.pool.free_frame(frame);
        }
    }
}
