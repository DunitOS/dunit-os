//! Range edits walk and retire one leaf table at a time.
use super::super::tlb;
use super::*;

const LEAF_ENTRIES: usize = 512;
const LEAF_BYTES: usize = LEAF_ENTRIES * PAGE_SIZE;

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

fn check_range(start: usize, end: usize) -> Result<(), AddressSpaceError> {
    if start > end || end > USER_SPACE_END || (start | end) & (PAGE_SIZE - 1) != 0 {
        return Err(AddressSpaceError::InvalidUserAddress);
    }
    Ok(())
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

#[derive(Default)]
struct Changed {
    first: usize,
    count: usize,
}

impl Changed {
    fn add(&mut self, addr: usize) {
        if self.count == 0 {
            self.first = addr;
        }
        self.count += 1;
    }

    fn invalidate(self, root: usize) {
        match self.count {
            0 => {}
            1 => {
                unsafe {
                    invalidate_if_active(root, self.first);
                }
                tlb::invalidate(root, self.first);
            }
            _ => {
                unsafe {
                    invalidate_if_active(root, tlb::USER_ROOT_FLUSH);
                }
                tlb::invalidate_user_root(root);
            }
        }
    }
}

impl AddressSpace {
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
        check_range(start, end)?;
        let mut page = start;
        while page < end {
            match self.walk_leaf(page)? {
                Walk::Missing(next) => page = next,
                Walk::Leaf(leaf) => {
                    let next = next_boundary(page, LEAF_BYTES).min(end);
                    if let Some(index) = leaf
                        .entries(page, next)
                        .iter()
                        .position(|pte| !pte.is_unused())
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
    ) -> Result<(), AddressSpaceError> {
        check_range(start, end)?;
        let pmm = get_pmm();
        let mut retired = [PhysicalAddress(0); LEAF_ENTRIES + 3];
        let mut page = start;
        while page < end {
            let leaf = match self.walk_leaf(page)? {
                Walk::Missing(next) => {
                    page = next;
                    continue;
                }
                Walk::Leaf(leaf) => leaf,
            };
            let next = next_boundary(page, LEAF_BYTES).min(end);
            let mut changed = Changed::default();
            let mut owned = 0;
            for (index, pte) in leaf.entries(page, next).iter().enumerate() {
                let old = pte.load();
                if old == 0 {
                    continue;
                }
                pte.set_unused();
                changed.add(page + index * PAGE_SIZE);
                if old & PTE_OWNED != 0 {
                    retired[owned] = PhysicalAddress((old & PTE_ADDR_MASK) as usize);
                    owned += 1;
                }
            }
            if changed.count != 0 {
                let tables = leaf.detach_empty(&mut retired[owned..]);
                changed.invalidate(self.root_frame.as_usize());
                self.owned_user_frames -= owned;
                self.page_table_frames -= tables;
                if let Some(pmm) = pmm {
                    for &frame in &retired[..owned + tables] {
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
        check_range(start, end)?;
        if flags.contains(PageFlags::GLOBAL) {
            return Err(AddressSpaceError::InvalidUserAddress);
        }
        let mut flags = flags | PageFlags::USER;
        flags.set(PageFlags::PRESENT, present);
        let mut page = start;
        while page < end {
            let leaf = match self.walk_leaf(page)? {
                Walk::Missing(next) => {
                    page = next;
                    continue;
                }
                Walk::Leaf(leaf) => leaf,
            };
            let next = next_boundary(page, LEAF_BYTES).min(end);
            let mut changed = Changed::default();
            for (index, pte) in leaf.entries(page, next).iter().enumerate() {
                let old = pte.load();
                if old != 0 {
                    pte.store((old & (PTE_ADDR_MASK | PTE_OWNED)) | flags.bits());
                    changed.add(page + index * PAGE_SIZE);
                }
            }
            changed.invalidate(self.root_frame.as_usize());
            page = next;
        }
        Ok(())
    }
}
