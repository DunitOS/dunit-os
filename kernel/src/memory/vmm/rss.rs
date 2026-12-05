//! Point-in-time accounting of resident user leaf mappings for smoke profiles.

use super::{
    page_table_from_phys, AddressSpace, AddressSpaceError, PageFlags, PageTableEntry,
    PhysicalAddress, PML4_KERNEL_START, PTE_ADDR_MASK, PTE_OWNED,
};

#[derive(Default)]
pub(crate) struct UserRss {
    pub(crate) owned: usize,
    pub(crate) borrowed: usize,
    pub(crate) inaccessible: usize,
    pub(crate) page_tables: usize,
}

impl AddressSpace {
    /// The caller holds the address-space lock throughout the walk.
    pub(crate) fn resident_user_pages(&self) -> Result<UserRss, AddressSpaceError> {
        let mut rss = UserRss { page_tables: self.page_table_frames, ..UserRss::default() };
        let root = unsafe { page_table_from_phys(self.root_frame) };
        count_leaves(&root.entries[..PML4_KERNEL_START], 4, &mut rss)?;
        Ok(rss)
    }
}

fn count_leaves(
    entries: &[PageTableEntry],
    level: usize,
    rss: &mut UserRss,
) -> Result<(), AddressSpaceError> {
    for entry in entries {
        let raw = entry.load();
        let flags = PageFlags::from_bits_truncate(raw);
        if !flags.contains(PageFlags::USER) {
            continue;
        }
        if level == 1 {
            // An inaccessible user PTE retains its frame, while an unpopulated
            // reservation has no leaf entry at all.
            if raw & PTE_OWNED != 0 {
                rss.owned += 1;
            } else {
                rss.borrowed += 1;
            }
            rss.inaccessible += usize::from(!flags.contains(PageFlags::PRESENT));
            continue;
        }
        if !flags.contains(PageFlags::PRESENT) {
            continue;
        }
        if flags.contains(PageFlags::HUGE) {
            return Err(AddressSpaceError::HugePageInPath);
        }
        let frame = PhysicalAddress((raw & PTE_ADDR_MASK) as usize);
        let child = unsafe { page_table_from_phys(frame) };
        count_leaves(&child.entries, level - 1, rss)?;
    }
    Ok(())
}
