//! Own every private xHCI DMA page, including contexts and scratchpads
//! that are handed to the hardware and otherwise reachable only by DMA.
use super::{DmaPage, XhciError, PAGE_SIZE};
use crate::drivers::dma::DmaRegion;
use alloc::vec::Vec;

// Maximum scratchpads (512 single-page pointers), connected root-port probes (32) and
// their bounded contexts/rings/buffers fit well within this ceiling.
const MAX_PAGES: usize = 1024;
const DMA32_END: usize = 1usize << 32;

pub(super) struct Arena {
    regions: Vec<DmaRegion>,
    published: bool,
}
impl Arena {
    pub fn new() -> Self {
        Self {
            regions: Vec::new(),
            published: false,
        }
    }
    pub fn allocate(&mut self) -> Result<DmaPage, XhciError> {
        if self.regions.len() == MAX_PAGES {
            return Err(XhciError::DmaAlloc);
        }
        // Reserve tracking storage before acquiring any physical resource.
        self.regions
            .try_reserve(1)
            .map_err(|_| XhciError::DmaAlloc)?;
        let mut region =
            DmaRegion::allocate_below(PAGE_SIZE, DMA32_END).ok_or(XhciError::DmaAlloc)?;
        if region.physical() == 0 || region.physical() % PAGE_SIZE != 0 {
            return Err(XhciError::DmaAlloc);
        }
        let page = DmaPage {
            phys: region.physical() as u64,
            virt: region.virtual_address(),
        };
        if self.published {
            region.publish();
        }
        self.regions.push(region);
        Ok(page)
    }
    pub fn publish(&mut self) {
        for region in &mut self.regions {
            region.publish();
        }
        self.published = true;
    }
    pub fn count(&self) -> usize {
        self.regions.len()
    }
    pub fn is_published(&self) -> bool {
        self.published
    }
    // Safety: the controller owner verified halt, reset/address removal and
    // disabled PCI bus mastering. Otherwise Drop quarantines published pages.
    pub unsafe fn retire_after_stop(&mut self) {
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        for region in &mut self.regions {
            region.retire_after_reset();
        }
        self.published = false;
        self.regions.clear();
    }
}
