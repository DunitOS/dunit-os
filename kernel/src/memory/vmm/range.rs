//! Range edits walk and retire one leaf table at a time.
use super::super::tlb;
use super::*;
use crate::user_vm::{ChangedPages, Invalidation, RangeRequirement, UserPageRange};

const LEAF_ENTRIES: usize = 512;
const LEAF_BYTES: usize = LEAF_ENTRIES * PAGE_SIZE;

struct RetiredBatch {
    next: Option<PhysicalAddress>,
    entries: usize,
}

const RETIRED_BATCH_CAPACITY: usize =
    (PAGE_SIZE - core::mem::size_of::<RetiredBatch>()) / core::mem::size_of::<PhysicalAddress>();

/// Owns detached PMM frames until the caller can release them outside VM locks.
#[derive(Default)]
pub(crate) struct RetiredUserFrames {
    head: Option<PhysicalAddress>,
}

impl RetiredUserFrames {
    /// The frames must be uniquely owned, fully unmapped, and past shootdown.
    unsafe fn append(&mut self, frames: &[PhysicalAddress]) {
        for batch in frames.chunks(RETIRED_BATCH_CAPACITY + 1) {
            let (head, entries) = batch.split_first().unwrap();
            // Store the list in its own retired frames. Unmapping must also
            // work during OOM recovery, when allocating list storage can fail.
            let node = phys_to_virt(head.as_usize()) as *mut RetiredBatch;
            node.write(RetiredBatch {
                next: self.head,
                entries: entries.len(),
            });
            core::ptr::copy_nonoverlapping(
                entries.as_ptr(),
                node.add(1).cast::<PhysicalAddress>(),
                entries.len(),
            );
            self.head = Some(*head);
        }
    }
}

impl Drop for RetiredUserFrames {
    fn drop(&mut self) {
        let Some(pmm) = get_pmm() else {
            return;
        };
        while let Some(head) = self.head {
            let node = phys_to_virt(head.as_usize()) as *const RetiredBatch;
            let batch = unsafe { node.read() };
            self.head = batch.next;
            let entries = unsafe {
                core::slice::from_raw_parts(node.add(1).cast::<PhysicalAddress>(), batch.entries)
            };
            for &frame in entries {
                pmm.free_frame(frame);
            }
            pmm.free_frame(head);
        }
    }
}

struct Leaf {
    p4: &'static PageTableEntry,
    p3_table: &'static PageTable,
    p3: &'static PageTableEntry,
    p2_table: &'static PageTable,
    p2: &'static PageTableEntry,
    table: &'static PageTable,
}

enum Walk {
    Missing(usize),
    Leaf(Leaf),
}

fn next_boundary(page: usize, size: usize) -> usize {
    (page & !(size - 1)) + size
}

fn check_range(start: usize, end: usize) -> Result<UserPageRange, AddressSpaceError> {
    USER_LOOKUP
        .checked_pages(start, end)
        .ok_or(AddressSpaceError::InvalidUserAddress)
}

impl Leaf {
    fn entries(&self, start: usize, end: usize) -> &[PageTableEntry] {
        let first = VirtualAddress(start).p1_index();
        let count = (end - start) / PAGE_SIZE;
        &self.table.entries[first..first + count]
    }

    fn detach_empty(self, retired: &mut [PhysicalAddress]) -> usize {
        if !self.table.is_empty() {
            return 0;
        }
        retired[0] = self.p2.addr();
        self.p2.set_unused();
        if !self.p2_table.is_empty() {
            return 1;
        }
        retired[1] = self.p3.addr();
        self.p3.set_unused();
        if !self.p3_table.is_empty() {
            return 2;
        }
        retired[2] = self.p4.addr();
        self.p4.set_unused();
        3
    }
}

fn invalidate_changed(changed: ChangedPages, root: usize) {
    match changed.invalidation() {
        Invalidation::None => {}
        Invalidation::Page(first) => {
            unsafe {
                invalidate_if_active(root, first);
            }
            tlb::invalidate(root, first);
        }
        Invalidation::Root => {
            unsafe {
                invalidate_if_active(root, tlb::USER_ROOT_FLUSH);
            }
            tlb::invalidate_user_root(root);
        }
    }
}

impl AddressSpace {
    /// Populate a process-reserved eager range. The process owner validates
    /// fixed/lazy/guard policy before this native mapping transaction.
    pub(crate) fn map_owned_range(
        &mut self,
        start: usize,
        end: usize,
        mut protection: impl FnMut(usize) -> (PageFlags, bool),
    ) -> Result<(), AddressSpaceError> {
        let range = USER_MAP
            .checked_pages(start, end)
            .ok_or(AddressSpaceError::InvalidUserAddress)?;
        range.populate(
            self,
            |space, page| {
                let (flags, present) = protection(page);
                space
                    .map_user_page_with_presence(VirtualAddress(page), flags, present)
                    .map(|_| ())
            },
            |space, prefix| {
                // Preserve the established eager mmap rollback/retirement path.
                let _ = space.unmap_mapped_in_range(prefix.start(), prefix.end(), None);
            },
        )
    }

    /// Frames are borrowed from a separately pinned shared-VM/cache owner.
    /// Mapping success never transfers physical-frame ownership to this tree.
    pub(crate) fn map_borrowed_range(
        &mut self,
        start: usize,
        frames: &[PhysicalAddress],
        flags: PageFlags,
    ) -> Result<(), AddressSpaceError> {
        let end = frames
            .len()
            .checked_mul(PAGE_SIZE)
            .and_then(|len| start.checked_add(len))
            .ok_or(AddressSpaceError::InvalidUserAddress)?;
        let range = USER_MAP
            .checked_pages(start, end)
            .ok_or(AddressSpaceError::InvalidUserAddress)?;
        range.populate(
            self,
            |space, page| {
                let virt = VirtualAddress(page);
                if space.translate_user_page(virt).ok().flatten().is_some() {
                    return Err(AddressSpaceError::InvalidUserAddress);
                }
                space.map_user_frame(virt, frames[(page - start) / PAGE_SIZE], flags)
            },
            |space, prefix| {
                // Preserve the prior single-page rollback and external pin owner.
                for page in prefix.pages() {
                    let _ = space.unmap_user_page(VirtualAddress(page));
                }
            },
        )
    }

    /// Swap in a prepared private frame while preserving the current protection.
    /// On success the address space takes ownership of the replacement.
    pub(crate) fn replace_borrowed_page(
        &mut self,
        virt: VirtualAddress,
        expected: PhysicalAddress,
        replacement: PhysicalAddress,
    ) -> Result<(), AddressSpaceError> {
        let page = virt.as_usize();
        if !USER_MAP.contains_page(page) {
            return Err(AddressSpaceError::InvalidUserAddress);
        }
        let Walk::Leaf(leaf) = self.walk_leaf(page)? else {
            return Err(AddressSpaceError::InvalidUserAddress);
        };
        let pte = leaf.table.get_entry(virt.p1_index());
        let old = pte.load();
        if leaf_state(old) != MappingState::Mapped(FrameOwnership::Borrowed)
            || old & PTE_ADDR_MASK != expected.as_usize() as u64
        {
            return Err(AddressSpaceError::InvalidUserAddress);
        }

        pte.set_raw(replacement, (old & !PTE_ADDR_MASK) | PTE_OWNED);
        self.owned_user_frames += 1;
        let root = self.root_frame.as_usize();
        unsafe {
            invalidate_if_active(root, page);
        }
        tlb::invalidate(root, page);
        Ok(())
    }

    fn walk_leaf(&self, page: usize) -> Result<Walk, AddressSpaceError> {
        let v = VirtualAddress(page);
        let root = unsafe { page_table_from_phys(self.root_frame) };
        let p4 = root.get_entry(v.p4_index());
        if p4.is_unused() {
            return Ok(Walk::Missing(next_boundary(page, 1 << 39)));
        }
        if p4.flags().contains(PageFlags::HUGE) {
            return Err(AddressSpaceError::HugePageInPath);
        }
        let p3_table = unsafe { page_table_from_phys(p4.addr()) };
        let p3 = p3_table.get_entry(v.p3_index());
        if p3.is_unused() {
            return Ok(Walk::Missing(next_boundary(page, 1 << 30)));
        }
        if p3.flags().contains(PageFlags::HUGE) {
            return Err(AddressSpaceError::HugePageInPath);
        }
        let p2_table = unsafe { page_table_from_phys(p3.addr()) };
        let p2 = p2_table.get_entry(v.p2_index());
        if p2.is_unused() {
            return Ok(Walk::Missing(next_boundary(page, LEAF_BYTES)));
        }
        if p2.flags().contains(PageFlags::HUGE) {
            return Err(AddressSpaceError::HugePageInPath);
        }
        Ok(Walk::Leaf(Leaf {
            p4,
            p3_table,
            p3,
            p2_table,
            p2,
            table: unsafe { page_table_from_phys(p2.addr()) },
        }))
    }

    pub(crate) fn first_mapped_in_range(
        &self,
        start: usize,
        end: usize,
    ) -> Result<Option<usize>, AddressSpaceError> {
        self.first_page_with_mapping_state(start, end, RangeRequirement::Vacant)
    }

    pub(crate) fn mapped_range_is_covered(
        &self,
        start: usize,
        end: usize,
    ) -> Result<bool, AddressSpaceError> {
        Ok(self
            .first_page_with_mapping_state(start, end, RangeRequirement::Mapped)?
            .is_none())
    }

    fn first_page_with_mapping_state(
        &self,
        start: usize,
        end: usize,
        want: RangeRequirement,
    ) -> Result<Option<usize>, AddressSpaceError> {
        let range = check_range(start, end)?;
        let mut page = range.start();
        let end = range.end();
        while page < end {
            match self.walk_leaf(page)? {
                Walk::Missing(_) if !want.accepts(MappingState::Vacant) => return Ok(Some(page)),
                Walk::Missing(next) => page = next,
                Walk::Leaf(leaf) => {
                    let next = next_boundary(page, LEAF_BYTES).min(end);
                    if let Some(index) = leaf
                        .entries(page, next)
                        .iter()
                        .position(|pte| !want.accepts(leaf_state(pte.load())))
                    {
                        return Ok(Some(page + index * PAGE_SIZE));
                    }
                    page = next;
                }
            }
        }
        Ok(None)
    }

    pub(crate) fn unmap_mapped_in_range(
        &mut self,
        start: usize,
        end: usize,
        mut deferred: Option<&mut RetiredUserFrames>,
    ) -> Result<(), AddressSpaceError> {
        let range = check_range(start, end)?;
        let pmm = get_pmm();
        let mut retired = [PhysicalAddress(0); LEAF_ENTRIES + 3];
        let mut page = range.start();
        let end = range.end();
        while page < end {
            let leaf = match self.walk_leaf(page)? {
                Walk::Missing(next) => {
                    page = next;
                    continue;
                }
                Walk::Leaf(leaf) => leaf,
            };
            let next = next_boundary(page, LEAF_BYTES).min(end);
            let mut changed = ChangedPages::default();
            let mut owned = 0;
            for (index, pte) in leaf.entries(page, next).iter().enumerate() {
                let old = pte.load();
                let state = leaf_state(old);
                if state == MappingState::Vacant {
                    continue;
                }
                pte.set_unused();
                changed.add(page + index * PAGE_SIZE);
                if state.owns_frame() {
                    retired[owned] = PhysicalAddress((old & PTE_ADDR_MASK) as usize);
                    owned += 1;
                }
            }
            if !changed.is_empty() {
                let tables = leaf.detach_empty(&mut retired[owned..]);
                invalidate_changed(changed, self.root_frame.as_usize());
                self.owned_user_frames -= owned;
                self.page_table_frames -= tables;
                let frames = &retired[..owned + tables];
                if let Some(deferred) = deferred.as_deref_mut() {
                    // Changed::invalidate completed before these frames can
                    // be written through the HHDM or returned to the PMM.
                    unsafe {
                        deferred.append(frames);
                    }
                } else if let Some(pmm) = pmm {
                    for &frame in frames {
                        pmm.free_frame(frame);
                    }
                }
            }
            page = next;
        }
        Ok(())
    }

    pub(crate) fn protect_mapped_in_range(
        &mut self,
        start: usize,
        end: usize,
        flags: PageFlags,
        present: bool,
    ) -> Result<(), AddressSpaceError> {
        let range = check_range(start, end)?;
        if flags.contains(PageFlags::GLOBAL) {
            return Err(AddressSpaceError::InvalidUserAddress);
        }
        let mut flags = flags | PageFlags::USER;
        flags.set(PageFlags::PRESENT, present);
        let hardware_flags = (PageFlags::ACCESSED | PageFlags::DIRTY).bits();
        let mut page = range.start();
        let end = range.end();
        while page < end {
            let leaf = match self.walk_leaf(page)? {
                Walk::Missing(next) => {
                    page = next;
                    continue;
                }
                Walk::Leaf(leaf) => leaf,
            };
            let next = next_boundary(page, LEAF_BYTES).min(end);
            let mut changed = ChangedPages::default();
            for (index, pte) in leaf.entries(page, next).iter().enumerate() {
                let old = pte.load();
                let state = leaf_state(old);
                if state == MappingState::Vacant {
                    continue;
                }
                let new = (old & (PTE_ADDR_MASK | PTE_OWNED)) | flags.bits();
                // Hardware access history does not change the effective protection.
                if (old ^ new) & !hardware_flags == 0 {
                    continue;
                }
                pte.store(new);
                changed.add(page + index * PAGE_SIZE);
            }
            invalidate_changed(changed, self.root_frame.as_usize());
            page = next;
        }
        Ok(())
    }
}
