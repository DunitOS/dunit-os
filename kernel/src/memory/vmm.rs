use super::pmm::{get_pmm, PhysicalAddress, PendingMappingFrame};
use crate::user_vm::{UserBounds, MappingState, FrameOwnership};
#[cfg(feature = "boot-smoke-tests")]
use crate::user_vm::page_aligned;
use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use crate::sync::SpinLock;

mod range;
pub(crate) use range::RetiredUserFrames;
#[cfg(feature = "boot-smoke-tests")]
mod rss;

const PAGE_SIZE: usize = crate::user_vm::PAGE_SIZE;
// Legacy lookup and range walks permit zero; individual maps/protection do not.
const USER_LOOKUP: UserBounds = UserBounds::new(0);
const USER_MAP: UserBounds = UserBounds::new(PAGE_SIZE);
const PML4_KERNEL_START: usize = 256;
const KERNEL_MMIO_BASE: usize = 0xFFFF_C000_0000_0000;
const KERNEL_MMIO_SIZE: usize = 0x0000_0080_0000_0000;
const UNINITIALIZED_ROOT: usize = usize::MAX;
const MAX_MMIO_RANGES: usize = 128;
const PTE_ADDR_MASK: u64 = 0x000F_FFFF_FFFF_F000;
// Available software bit 9 marks leaf frames owned by `AddressSpace` (not shared/page-cache).
const PTE_OWNED: u64 = 1 << 9;

fn leaf_state(raw: u64) -> MappingState {
    if raw == 0 { MappingState::Vacant }
    else if raw & PTE_OWNED != 0 { MappingState::Mapped(FrameOwnership::Owned) }
    else { MappingState::Mapped(FrameOwnership::Borrowed) }
}


#[derive(Clone, Copy)]
struct MmioRange {
    start: usize,
    length: usize,
}

impl MmioRange {
    const EMPTY: Self = Self {
        start: 0,
        length: 0,
    };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VirtualAddress(pub usize);

impl VirtualAddress {
    pub fn as_usize(&self) -> usize {
        self.0
    }

    pub fn from_usize(addr: usize) -> Self {
        Self(addr)
    }

    fn p4_index(&self) -> usize {
        (self.0 >> 39) & 0x1FF
    }

    fn p3_index(&self) -> usize {
        (self.0 >> 30) & 0x1FF
    }

    fn p2_index(&self) -> usize {
        (self.0 >> 21) & 0x1FF
    }

    fn p1_index(&self) -> usize {
        (self.0 >> 12) & 0x1FF
    }

    fn offset(&self) -> usize {
        self.0 & 0xFFF
    }
}

bitflags::bitflags! {
    #[derive(Clone, Copy)]
    pub struct PageFlags: u64 {
        const PRESENT = 1 << 0;
        const WRITABLE = 1 << 1;
        const USER = 1 << 2;
        const WRITE_THROUGH = 1 << 3;
        const NO_CACHE = 1 << 4;
        const ACCESSED = 1 << 5;
        const DIRTY = 1 << 6;
        const HUGE = 1 << 7;
        const GLOBAL = 1 << 8;
        const NO_EXECUTE = 1 << 63;
    }
}

#[repr(C, align(4096))]
pub struct PageTable {
    entries: [PageTableEntry; 512],
}

impl PageTable {
    pub const fn new() -> Self {
        Self {
            entries: [const { PageTableEntry::new() }; 512],
        }
    }

    pub fn zero(&self) {
        for entry in self.entries.iter() {
            entry.set_unused();
        }
    }

    pub fn get_entry(&self, index: usize) -> &PageTableEntry {
        &self.entries[index]
    }

    pub fn is_empty(&self) -> bool {
        self.entries.iter().all(PageTableEntry::is_unused)
    }

}

// Hardware updates accessed/dirty bits while software walks these tables.
// Shared atomic entries avoid whole-table mutable references, including when
// MMIO publication refreshes a root whose user half is being accessed.
#[repr(transparent)]
pub struct PageTableEntry {
    entry: AtomicU64,
}

const _: () = {
    assert!(core::mem::size_of::<PageTableEntry>() == 8);
    assert!(core::mem::align_of::<PageTableEntry>() == 8);
    assert!(core::mem::size_of::<PageTable>() == PAGE_SIZE);
    assert!(core::mem::align_of::<PageTable>() == PAGE_SIZE);
};

impl PageTableEntry {
    pub const fn new() -> Self {
        Self { entry: AtomicU64::new(0) }
    }

    fn load(&self) -> u64 {
        self.entry.load(Ordering::Acquire)
    }

    fn store(&self, value: u64) {
        self.entry.store(value, Ordering::Release);
    }

    pub fn is_unused(&self) -> bool {
        self.load() == 0
    }

    pub fn set_unused(&self) {
        self.store(0);
    }

    pub fn flags(&self) -> PageFlags {
        PageFlags::from_bits_truncate(self.load())
    }

    pub fn addr(&self) -> PhysicalAddress {
        PhysicalAddress((self.load() & PTE_ADDR_MASK) as usize)
    }

    pub fn set(&self, addr: PhysicalAddress, flags: PageFlags) {
        self.store((addr.as_usize() as u64) | flags.bits());
    }

    pub fn set_raw(&self, addr: PhysicalAddress, raw_flags: u64) {
        self.store((addr.as_usize() as u64) | raw_flags);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddressSpaceError {
    NoPhysicalMemoryManager,
    OutOfMemory,
    InvalidUserAddress,
    HugePageInPath,
    KernelRootNotInitialized,
}

pub struct AddressSpace {
    root_frame: PhysicalAddress,
    owned_user_frames: usize,
    page_table_frames: usize,
}

impl AddressSpace {
    pub fn new() -> Result<Self, AddressSpaceError> {
        let pmm = get_pmm().ok_or(AddressSpaceError::NoPhysicalMemoryManager)?;
        let root_frame = pmm
            .alloc_frame_reclaim()
            .ok_or(AddressSpaceError::OutOfMemory)?;
        let root_table = unsafe { page_table_from_phys(root_frame) };
        root_table.zero();

        if let Err(error) = unsafe { sync_kernel_half_into(root_frame.as_usize()) } {
            pmm.free_frame(root_frame);
            return Err(error);
        }

        Ok(Self {
            root_frame,
            owned_user_frames: 0,
            page_table_frames: 1,
        })
    }

    pub fn root_frame(&self) -> PhysicalAddress {
        self.root_frame
    }

    pub fn user_frame_count(&self) -> usize {
        self.owned_user_frames
    }
    #[cfg(feature = "boot-smoke-tests")]
    pub(super) fn page_table_frame_count(&self) -> usize {
        self.page_table_frames
    }

    pub fn translate_user_page(
        &self,
        virt: VirtualAddress,
    ) -> Result<Option<PhysicalAddress>, AddressSpaceError> {
        self.user_page_mapping(virt)
            .map(|mapping| mapping.map(|(phys, _)| phys))
    }

    pub fn user_page_flags(
        &self,
        virt: VirtualAddress,
    ) -> Result<Option<PageFlags>, AddressSpaceError> {
        self.user_page_mapping(virt)
            .map(|mapping| mapping.map(|(_, flags)| flags))
    }

    pub fn user_page_mapping(
        &self,
        virt: VirtualAddress,
    ) -> Result<Option<(PhysicalAddress, PageFlags)>, AddressSpaceError> {
        user_page_mapping_from_root(self.root_frame, virt)
    }

    pub fn map_user_page(
        &mut self,
        virt: VirtualAddress,
        flags: PageFlags,
    ) -> Result<PhysicalAddress, AddressSpaceError> {
        self.map_user_page_with_presence(virt, flags, true)
    }

    pub(crate) fn map_user_page_with_presence(
        &mut self,
        virt: VirtualAddress,
        flags: PageFlags,
        present: bool,
    ) -> Result<PhysicalAddress, AddressSpaceError> {
        let virt_addr = virt.as_usize();
        if !USER_MAP.contains_page(virt_addr) {
            return Err(AddressSpaceError::InvalidUserAddress);
        }

        let pmm = get_pmm().ok_or(AddressSpaceError::NoPhysicalMemoryManager)?;
        let frame = pmm
            .alloc_frame_reclaim()
            .ok_or(AddressSpaceError::OutOfMemory)?;
        let reservation = unsafe { PendingMappingFrame::from_allocated(pmm, frame) };
        unsafe {
            core::ptr::write_bytes(phys_to_virt(frame.as_usize()) as *mut u8, 0, PAGE_SIZE);
        }
        self.map_user_page_with_frame(virt, frame, flags, present)?;
        Ok(reservation.commit())
    }

    /// Maps a caller-allocated zeroed PMM frame into the address space and transfers
    /// ownership so `unmap_user_page` / `Drop` release it automatically.
    pub(crate) fn map_user_page_with_frame(
        &mut self,
        virt: VirtualAddress,
        frame: PhysicalAddress,
        flags: PageFlags,
        present: bool,
    ) -> Result<(), AddressSpaceError> {
        let mut user_flags = flags | PageFlags::USER;
        user_flags.set(PageFlags::PRESENT, present);
        self.map_user_frame_raw(virt, frame, user_flags.bits() | PTE_OWNED)?;
        self.owned_user_frames += 1;
        Ok(())
    }

    /// Removes a userspace page (O(1) owned frame return) and reclaims any
    /// resulting empty user P1/P2/P3 page tables back to PMM after TLB invalidation.
    pub fn unmap_user_page(&mut self, virt: VirtualAddress) -> Result<bool, AddressSpaceError> {
        let virt_addr = virt.as_usize();
        if !USER_MAP.contains_page(virt_addr) {
            return Err(AddressSpaceError::InvalidUserAddress);
        }

        let (p4_entry, p3_table, p3_entry, p2_table, p2_entry, p1_table, p1_entry) = unsafe {
            let root = page_table_from_phys(self.root_frame);
            let p4 = root.get_entry(virt.p4_index());
            if p4.is_unused() {
                return Ok(false);
            }
            if p4.flags().contains(PageFlags::HUGE) {
                return Err(AddressSpaceError::HugePageInPath);
            }
            let p3_table = page_table_from_phys(p4.addr());
            let p3 = p3_table.get_entry(virt.p3_index());
            if p3.is_unused() {
                return Ok(false);
            }
            if p3.flags().contains(PageFlags::HUGE) {
                return Err(AddressSpaceError::HugePageInPath);
            }
            let p2_table = page_table_from_phys(p3.addr());
            let p2 = p2_table.get_entry(virt.p2_index());
            if p2.is_unused() {
                return Ok(false);
            }
            if p2.flags().contains(PageFlags::HUGE) {
                return Err(AddressSpaceError::HugePageInPath);
            }
            let p1_table = page_table_from_phys(p2.addr());
            let p1 = p1_table.get_entry(virt.p1_index());
            (p4, p3_table, p3, p2_table, p2, p1_table, p1)
        };

        let old_raw = p1_entry.load();
        if old_raw == 0 {
            return Ok(false);
        }
        p1_entry.set_unused();
        unsafe {
            if read_cr3() == self.root_frame.as_usize() {
                flush_page(virt_addr);
            }
        }
        super::tlb::invalidate(self.root_frame.as_usize(), virt_addr);

        let pmm = get_pmm();
        if leaf_state(old_raw).owns_frame() {
            self.owned_user_frames = self.owned_user_frames.saturating_sub(1);
            if let Some(pmm) = pmm {
                pmm.free_frame(PhysicalAddress((old_raw & PTE_ADDR_MASK) as usize));
            }
        }

        // Reclaim empty leaf/intermediate page tables bottom-up after invalidating
        // paging-structure caches on active roots.
        let root_addr = self.root_frame.as_usize();
        if p1_table.is_empty() {
            let p1_phys = p2_entry.addr();
            p2_entry.set_unused();
            self.reclaim_table_frame(root_addr, virt_addr, p1_phys, pmm);
            if p2_table.is_empty() {
                let p2_phys = p3_entry.addr();
                p3_entry.set_unused();
                self.reclaim_table_frame(root_addr, virt_addr, p2_phys, pmm);
                if p3_table.is_empty() {
                    let p3_phys = p4_entry.addr();
                    p4_entry.set_unused();
                    self.reclaim_table_frame(root_addr, virt_addr, p3_phys, pmm);
                }
            }
        }
        Ok(true)
    }

    fn reclaim_table_frame(
        &mut self,
        root_addr: usize,
        virt_addr: usize,
        table_phys: PhysicalAddress,
        pmm: Option<&'static super::pmm::PhysicalMemoryManager>,
    ) {
        unsafe {
            if read_cr3() == root_addr {
                flush_page(virt_addr);
            }
        }
        super::tlb::invalidate(root_addr, virt_addr);
        self.page_table_frames = self.page_table_frames.saturating_sub(1);
        if let Some(pmm) = pmm {
            pmm.free_frame(table_phys);
        }
    }

    pub fn map_user_frame(
        &mut self,
        virt: VirtualAddress,
        phys: PhysicalAddress,
        flags: PageFlags,
    ) -> Result<(), AddressSpaceError> {
        let user_flags = flags | PageFlags::PRESENT | PageFlags::USER;
        self.map_user_frame_raw(virt, phys, user_flags.bits())
    }

    fn map_user_frame_raw(
        &mut self,
        virt: VirtualAddress,
        phys: PhysicalAddress,
        raw_flags: u64,
    ) -> Result<(), AddressSpaceError> {
        self.map_user_frame_raw_with(virt, phys, raw_flags, |pool| pool.alloc_frame_reclaim())
    }

    /// Build a missing table suffix off-tree. No fallible allocation follows
    /// its first publication, so partial OOM cannot strand empty table frames
    /// or leave a half-installed page-table path.
    fn map_user_frame_raw_with(
        &mut self,
        virt: VirtualAddress,
        phys: PhysicalAddress,
        raw_flags: u64,
        mut alloc_table: impl FnMut(&super::pmm::PhysicalMemoryManager) -> Option<PhysicalAddress>,
    ) -> Result<(), AddressSpaceError> {
        let virt_addr = virt.as_usize();
        if !USER_MAP.admits_leaf(
            virt_addr,
            phys.as_usize(),
            (raw_flags & PageFlags::GLOBAL.bits()) != 0,
        ) {
            return Err(AddressSpaceError::InvalidUserAddress);
        }

        let indices = [virt.p4_index(), virt.p3_index(), virt.p2_index()];
        let table_flags = PageFlags::PRESENT | PageFlags::WRITABLE | PageFlags::USER;
        let mut table = unsafe { page_table_from_phys(self.root_frame) };
        let mut ancestors: [Option<&PageTableEntry>; 3] = [None; 3];
        let mut missing = None;
        for (level, index) in indices.into_iter().enumerate() {
            let entry = table.get_entry(index);
            if entry.is_unused() {
                missing = Some((level, entry));
                break;
            }
            if entry.flags().contains(PageFlags::HUGE) {
                return Err(AddressSpaceError::HugePageInPath);
            }
            ancestors[level] = Some(entry);
            table = unsafe { page_table_from_phys(entry.addr()) };
        }

        if let Some((level, parent)) = missing {
            let count = 3 - level;
            let pool = get_pmm().ok_or(AddressSpaceError::NoPhysicalMemoryManager)?;
            let mut pending: [Option<(PhysicalAddress, PendingMappingFrame<'_>)>; 3] =
                [const { None }; 3];
            for slot in &mut pending[..count] {
                let frame = alloc_table(pool).ok_or(AddressSpaceError::OutOfMemory)?;
                let reservation = unsafe { PendingMappingFrame::from_allocated(pool, frame) };
                unsafe { page_table_from_phys(frame) }.zero();
                *slot = Some((frame, reservation));
            }
            // Link the detached suffix and its leaf; the live root still has
            // an unused parent entry. All frames remain uniquely reserved.
            for index in 0..count - 1 {
                let next = pending[index + 1].as_ref().unwrap().0;
                let table = unsafe { page_table_from_phys(pending[index].as_ref().unwrap().0) };
                table.get_entry(indices[level + index + 1]).set(next, table_flags);
            }
            let last = pending[count - 1].as_ref().unwrap().0;
            unsafe { page_table_from_phys(last) }
                .get_entry(virt.p1_index()).set_raw(phys, raw_flags);
            let first = pending[0].as_ref().unwrap().0;
            for entry in ancestors.into_iter().flatten() {
                if !entry.flags().contains(PageFlags::USER) {
                    entry.entry.fetch_or(PageFlags::USER.bits(), Ordering::AcqRel);
                }
            }
            for (_, reservation) in pending.into_iter().flatten() {
                reservation.commit();
            }
            self.page_table_frames += count;
            parent.set(first, table_flags);
        } else {
            let entry = table.get_entry(virt.p1_index());
            if !entry.is_unused() {
                return Err(AddressSpaceError::InvalidUserAddress);
            }
            for ancestor in ancestors.into_iter().flatten() {
                if !ancestor.flags().contains(PageFlags::USER) {
                    ancestor.entry.fetch_or(PageFlags::USER.bits(), Ordering::AcqRel);
                }
            }
            entry.set_raw(phys, raw_flags);
        }
        unsafe {
            if read_cr3() == self.root_frame.as_usize() {
                flush_page(virt_addr);
            }
        }
        Ok(())
    }

    /// Populate a freshly reserved, owned snapshot page under this address
    /// space's lock. Never dereference a user virtual address in CPL0; copy
    /// through the verified physical backing. A read-only mapping may be
    /// initialized by its kernel owner without ever exposing user WRITE.
    pub(crate) fn copy_owned_snapshot_page(
        &mut self, virt: VirtualAddress, bytes: &[u8], writable: bool,
    ) -> Result<(), AddressSpaceError> {
        if !USER_MAP.contains_page(virt.as_usize()) || bytes.len() > PAGE_SIZE {
            return Err(AddressSpaceError::InvalidUserAddress);
        }
        let entry = user_page_entry_from_root(self.root_frame, virt)?
            .ok_or(AddressSpaceError::InvalidUserAddress)?;
        let raw = entry.load();
        let flags = PageFlags::from_bits_truncate(raw);
        if raw & PTE_OWNED == 0
            || !flags.contains(PageFlags::PRESENT | PageFlags::USER | PageFlags::NO_EXECUTE)
            || flags.contains(PageFlags::WRITABLE) != writable {
            return Err(AddressSpaceError::InvalidUserAddress);
        }
        let frame = (raw & PTE_ADDR_MASK) as usize;
        unsafe {
            core::ptr::copy_nonoverlapping(bytes.as_ptr(), phys_to_virt(frame) as *mut u8, bytes.len());
        }
        Ok(())
    }

    /// Change access to an existing user page, including PROT_NONE (not present).
    pub fn protect_user_page(
        &mut self,
        virt: VirtualAddress,
        flags: PageFlags,
        present: bool,
    ) -> Result<bool, AddressSpaceError> {
        let addr = virt.as_usize();
        if !USER_MAP.contains_page(addr) || flags.contains(PageFlags::GLOBAL) {
            return Err(AddressSpaceError::InvalidUserAddress);
        }
        let Some((phys, _)) = self.user_page_mapping(virt)? else {
            return Ok(false);
        };
        unsafe {
            let root = page_table_from_phys(self.root_frame);
            let p3 = page_table_from_phys(root.get_entry(virt.p4_index()).addr());
            let p2 = page_table_from_phys(p3.get_entry(virt.p3_index()).addr());
            let p1 = page_table_from_phys(p2.get_entry(virt.p2_index()).addr());
            let entry = p1.get_entry(virt.p1_index());
            let owned_bit = entry.load() & PTE_OWNED;
            let mut new_flags = flags | PageFlags::USER;
            if present {
                new_flags |= PageFlags::PRESENT;
            }
            entry.set_raw(phys, new_flags.bits() | owned_bit);
            if read_cr3() == self.root_frame.as_usize() {
                flush_page(addr);
            }
        }
        super::tlb::invalidate(self.root_frame.as_usize(),addr);
        Ok(true)
    }

    pub unsafe fn activate(&self) -> ActiveAddressSpace {
        let previous_cr3 = read_cr3();
        switch_to_root_frame(self.root_frame.as_usize());
        ActiveAddressSpace { previous_cr3 }
    }

}

#[cfg(feature = "boot-smoke-tests")]
pub(crate) fn verify_new_table_path_transaction() -> bool {
    fn check() -> Option<()> {
        let pool = get_pmm()?;
        let mut space = AddressSpace::new().ok()?;
        let frame = pool.alloc_frame()?;
        let pending = unsafe { PendingMappingFrame::from_allocated(pool, frame) };
        let page = VirtualAddress(0x20_0000);
        let flags = (PageFlags::PRESENT | PageFlags::WRITABLE | PageFlags::USER | PageFlags::NO_EXECUTE).bits();
        let initial_tables = space.page_table_frames;
        let initial_free = pool.available_memory();
        // Inject allocation failure at each missing level, allocating real
        // earlier table frames. Nothing may enter the root until all exist.
        for allowed in 0..3 {
            let mut allocations = 0;
            let result = space.map_user_frame_raw_with(page, frame, flags, |pool| {
                if allocations == allowed { return None; }
                allocations += 1;
                pool.alloc_frame()
            });
            if result != Err(AddressSpaceError::OutOfMemory)
                || allocations != allowed
                || space.page_table_frames != initial_tables
                || space.translate_user_page(page).ok()?.is_some()
                || pool.available_memory() != initial_free {
                return None;
            }
        }
        // Real insertion and final removal still use the same path.
        space.map_user_frame_raw(page, frame, flags).ok()?;
        if space.translate_user_page(page).ok()? != Some(frame)
            || space.page_table_frames != initial_tables + 3
            || !space.unmap_user_page(page).ok()?
            || space.page_table_frames != initial_tables
            || pool.available_memory() != initial_free {
            return None;
        }
        drop(pending);
        Some(())
    }
    check().is_some()
}

fn user_page_entry_from_root(
    root_frame: PhysicalAddress,
    virt: VirtualAddress,
) -> Result<Option<&'static PageTableEntry>, AddressSpaceError> {
    if !USER_LOOKUP.contains(virt.as_usize()) {
        return Err(AddressSpaceError::InvalidUserAddress);
    }

    unsafe {
        let root = page_table_from_phys(root_frame);
        let p4 = root.get_entry(virt.p4_index());
        if p4.is_unused() {
            return Ok(None);
        }
        if p4.flags().contains(PageFlags::HUGE) {
            return Err(AddressSpaceError::HugePageInPath);
        }

        let p3_table = page_table_from_phys(p4.addr());
        let p3 = p3_table.get_entry(virt.p3_index());
        if p3.is_unused() {
            return Ok(None);
        }
        if p3.flags().contains(PageFlags::HUGE) {
            return Err(AddressSpaceError::HugePageInPath);
        }

        let p2_table = page_table_from_phys(p3.addr());
        let p2 = p2_table.get_entry(virt.p2_index());
        if p2.is_unused() {
            return Ok(None);
        }
        if p2.flags().contains(PageFlags::HUGE) {
            return Err(AddressSpaceError::HugePageInPath);
        }

        let p1_table = page_table_from_phys(p2.addr());
        let p1 = p1_table.get_entry(virt.p1_index());
        if p1.is_unused() {
            return Ok(None);
        }

        Ok(Some(p1))
    }
}


fn user_page_mapping_from_root(
    root_frame: PhysicalAddress,
    virt: VirtualAddress,
) -> Result<Option<(PhysicalAddress, PageFlags)>, AddressSpaceError> {
    Ok(user_page_entry_from_root(root_frame, virt)?.map(|entry| {
        let raw = entry.load();
        (PhysicalAddress((raw & PTE_ADDR_MASK) as usize + virt.offset()), PageFlags::from_bits_truncate(raw))
    }))
}

/// Returns the flags for a user page in the currently active address space.
/// This is used by syscall copy helpers before touching an untrusted pointer.
pub fn active_user_page_flags(
    virt: VirtualAddress,
) -> Result<Option<PageFlags>, AddressSpaceError> {
    let root = unsafe { PhysicalAddress(read_cr3()) };
    user_page_mapping_from_root(root, virt).map(|mapping| mapping.map(|(_, flags)| flags))
}

/// Maps a frame into the user half of the currently active address space.
///
/// Process ELF loading should use [`AddressSpace`] so ownership remains
/// explicit. This entry point exists for the early ring-3 syscall smoke test,
/// which runs before a userspace process is scheduled.
#[cfg(feature = "boot-smoke-tests")]
pub unsafe fn map_active_user_frame(
    virt: VirtualAddress,
    phys: PhysicalAddress,
    flags: PageFlags,
) -> Result<(), AddressSpaceError> {
    let virt_addr = virt.as_usize();
    if !USER_MAP.contains_page(virt_addr) || !page_aligned(phys.as_usize()) {
        return Err(AddressSpaceError::InvalidUserAddress);
    }

    let root = page_table_from_phys(PhysicalAddress(read_cr3()));
    let p3 = ensure_active_user_table(root.get_entry(virt.p4_index()))?;
    let p2 = ensure_active_user_table(p3.get_entry(virt.p3_index()))?;
    let p1 = ensure_active_user_table(p2.get_entry(virt.p2_index()))?;
    p1.get_entry(virt.p1_index())
        .set(phys, flags | PageFlags::PRESENT | PageFlags::USER);
    flush_page(virt_addr);
    Ok(())
}

/// Makes an existing active mapping reachable from ring 3, including every
/// parent table entry. Huge pages are valid leaves at the P3 or P2 level.
#[cfg(feature = "boot-smoke-tests")]
pub unsafe fn mark_active_mapping_user(virt: VirtualAddress) -> Result<(), AddressSpaceError> {
    let root = page_table_from_phys(PhysicalAddress(read_cr3()));
    let p4 = root.get_entry(virt.p4_index());
    mark_entry_user(p4)?;

    let p3_table = page_table_from_phys(p4.addr());
    let p3 = p3_table.get_entry(virt.p3_index());
    mark_entry_user(p3)?;
    if p3.flags().contains(PageFlags::HUGE) {
        flush_page(virt.as_usize());
        return Ok(());
    }

    let p2_table = page_table_from_phys(p3.addr());
    let p2 = p2_table.get_entry(virt.p2_index());
    mark_entry_user(p2)?;
    if p2.flags().contains(PageFlags::HUGE) {
        flush_page(virt.as_usize());
        return Ok(());
    }

    let p1_table = page_table_from_phys(p2.addr());
    mark_entry_user(p1_table.get_entry(virt.p1_index()))?;
    flush_page(virt.as_usize());
    Ok(())
}

#[cfg(feature = "boot-smoke-tests")]
unsafe fn ensure_active_user_table(
    entry: &PageTableEntry,
) -> Result<&'static PageTable, AddressSpaceError> {
    if !entry.is_unused() {
        if entry.flags().contains(PageFlags::HUGE) {
            return Err(AddressSpaceError::HugePageInPath);
        }
        entry.entry.fetch_or((PageFlags::USER | PageFlags::WRITABLE).bits(), Ordering::AcqRel);
        return Ok(page_table_from_phys(entry.addr()));
    }

    let pmm = get_pmm().ok_or(AddressSpaceError::NoPhysicalMemoryManager)?;
    let frame = pmm.alloc_frame().ok_or(AddressSpaceError::OutOfMemory)?;
    let table = page_table_from_phys(frame);
    table.zero();
    entry.set(
        frame,
        PageFlags::PRESENT | PageFlags::WRITABLE | PageFlags::USER,
    );
    Ok(table)
}

#[cfg(feature = "boot-smoke-tests")]
fn mark_entry_user(entry: &PageTableEntry) -> Result<(), AddressSpaceError> {
    if entry.is_unused() {
        return Err(AddressSpaceError::InvalidUserAddress);
    }
    entry.entry.fetch_or(PageFlags::USER.bits(), Ordering::AcqRel);
    Ok(())
}

unsafe fn flush_page(virt: usize) {
    core::arch::asm!("invlpg [{}]", in(reg) virt, options(nostack, preserves_flags));
}
/// Lock-free invalidation for local edits and the NMI receiver. Kernel page
/// invalidations use root=0; whole-root invalidations affect only user entries.
pub(super) unsafe fn invalidate_if_active(root: usize, page: usize) {
    if root != 0 && read_cr3() != root {
        return;
    }
    if page == super::tlb::USER_ROOT_FLUSH {
        // User entries are never global. Reload the current root without
        // publishing it again, so this remains safe in the NMI receiver.
        core::arch::asm!("mov cr3, {}", in(reg) root, options(nostack, preserves_flags));
    } else {
        flush_page(page);
    }
}


impl Drop for AddressSpace {
    fn drop(&mut self) {
        assert_eq!(super::tlb::active_mask(self.root_frame.as_usize()),0,"destroy active address space");
        let Some(pmm) = get_pmm() else {
            return;
        };
        unsafe {
            let root = page_table_from_phys(self.root_frame);
            for i4 in 0..PML4_KERNEL_START {
                let p4 = root.get_entry(i4);
                if p4.is_unused() || p4.flags().contains(PageFlags::HUGE) {
                    continue;
                }
                let p3_phys = p4.addr();
                let p3_table = page_table_from_phys(p3_phys);
                for i3 in 0..512 {
                    let p3 = p3_table.get_entry(i3);
                    if p3.is_unused() || p3.flags().contains(PageFlags::HUGE) {
                        continue;
                    }
                    let p2_phys = p3.addr();
                    let p2_table = page_table_from_phys(p2_phys);
                    for i2 in 0..512 {
                        let p2 = p2_table.get_entry(i2);
                        if p2.is_unused() || p2.flags().contains(PageFlags::HUGE) {
                            continue;
                        }
                        let p1_phys = p2.addr();
                        let p1_table = page_table_from_phys(p1_phys);
                        for i1 in 0..512 {
                            let raw = p1_table.get_entry(i1).load();
                            if leaf_state(raw).owns_frame() {
                                pmm.free_frame(PhysicalAddress((raw & PTE_ADDR_MASK) as usize));
                            }
                        }
                        pmm.free_frame(p1_phys);
                    }
                    pmm.free_frame(p2_phys);
                }
                pmm.free_frame(p3_phys);
            }
        }
        pmm.free_frame(self.root_frame);
    }
}

pub struct ActiveAddressSpace {
    previous_cr3: usize,
}

impl Drop for ActiveAddressSpace {
    fn drop(&mut self) {
        unsafe {
            switch_to_root_frame(self.previous_cr3);
        }
    }
}

#[cfg(feature = "boot-smoke-tests")]
pub fn run_address_space_smoke() -> bool {
    super::serial_write("[ADDRSPACE-TEST] START\r\n");

    let previous_cr3 = unsafe { read_cr3() };
    let mut address_space = match AddressSpace::new() {
        Ok(address_space) => address_space,
        Err(_) => {
            super::serial_write("[ADDRSPACE-TEST] create failed\r\n");
            return false;
        }
    };

    let user_page = VirtualAddress::from_usize(0x0040_0000);
    if address_space
        .map_user_page(user_page, PageFlags::WRITABLE)
        .is_err()
    {
        super::serial_write("[ADDRSPACE-TEST] map failed\r\n");
        return false;
    }

    // Emulate an address space created before a new kernel PML4 slot appears.
    // Activation must refresh the complete shared kernel half before CR3 changes.
    let kernel_root_frame = KERNEL_ROOT_FRAME.load(Ordering::Acquire);
    let kernel_root = unsafe { page_table_from_phys(PhysicalAddress(kernel_root_frame)) };
    let kernel_slot =
        match (PML4_KERNEL_START..512).find(|idx| !kernel_root.get_entry(*idx).is_unused()) {
            Some(index) => index,
            None => {
                super::serial_write("[ADDRSPACE-TEST] no kernel mapping found\r\n");
                return false;
            }
        };
    let expected_kernel_entry = kernel_root.get_entry(kernel_slot).load();
    unsafe {
        page_table_from_phys(address_space.root_frame)
            .get_entry(kernel_slot)
            .set_unused();
    }

    unsafe {
        let _active = address_space.activate();
        super::serial_write("[ADDRSPACE-TEST] switched\r\n");

        let active_root = page_table_from_phys(address_space.root_frame);
        if active_root.get_entry(kernel_slot).load() != expected_kernel_entry {
            super::serial_write("[ADDRSPACE-TEST] kernel half refresh failed\r\n");
            return false;
        }
        super::serial_write("[ADDRSPACE-TEST] kernel half refreshed\r\n");

        let ptr = user_page.as_usize() as *mut u64;
        core::ptr::write_volatile(ptr, 0x4455_4E49_544F_5341);
        if core::ptr::read_volatile(ptr) != 0x4455_4E49_544F_5341 {
            super::serial_write("[ADDRSPACE-TEST] user page check failed\r\n");
            return false;
        }
    }

    if unsafe { read_cr3() } != previous_cr3 {
        super::serial_write("[ADDRSPACE-TEST] restore failed\r\n");
        return false;
    }

    let Some(first_mmio) = map_mmio_region(0xFEE0_0000, PAGE_SIZE) else {
        super::serial_write("[MMIO-ALLOC-TEST] first map failed\r\n");
        return false;
    };
    if !unmap_mmio_region(first_mmio, PAGE_SIZE) {
        super::serial_write("[MMIO-ALLOC-TEST] unmap failed\r\n");
        return false;
    }
    let Some(second_mmio) = map_mmio_region(0xFEE0_0000, PAGE_SIZE) else {
        super::serial_write("[MMIO-ALLOC-TEST] remap failed\r\n");
        return false;
    };
    if second_mmio != first_mmio || !unmap_mmio_region(second_mmio, PAGE_SIZE) {
        super::serial_write("[MMIO-ALLOC-TEST] range was not reused\r\n");
        return false;
    }
    super::serial_write("[MMIO-ALLOC-TEST] OK\r\n");

    super::serial_write("[ADDRSPACE-TEST] OK\r\n");
    true
}

unsafe fn sync_kernel_half_into(root_frame: usize) -> Result<(), AddressSpaceError> {
    let _mappings=MMIO_STATE.lock();
    sync_kernel_half_locked(root_frame)
}
unsafe fn sync_kernel_half_locked(root_frame: usize) -> Result<(), AddressSpaceError> {
    let kernel_root_frame = KERNEL_ROOT_FRAME.load(Ordering::Acquire);
    if kernel_root_frame == UNINITIALIZED_ROOT {
        return Err(AddressSpaceError::KernelRootNotInitialized);
    }
    if root_frame == kernel_root_frame {
        return Ok(());
    }

    let kernel_root = &*(phys_to_virt(kernel_root_frame) as *const PageTable);
    let root = page_table_from_phys(PhysicalAddress(root_frame));
    for idx in PML4_KERNEL_START..512 {
        root.entries[idx].store(kernel_root.entries[idx].load());
    }
    Ok(())
}

// The caller protects software mapping transactions with its AS/MMIO lock and
// owns the table frames for the whole access. Hardware page walks may coexist.
unsafe fn page_table_from_phys(phys: PhysicalAddress) -> &'static PageTable {
    &*(phys_to_virt(phys.as_usize()) as *const PageTable)
}

unsafe fn read_cr3() -> usize {
    let cr3: usize;
    core::arch::asm!("mov {}, cr3", out(reg) cr3, options(nomem, nostack, preserves_flags));
    cr3 & !(PAGE_SIZE - 1)
}

unsafe fn write_cr3(cr3: usize) {
    super::tlb::publish_root(cr3 & !(PAGE_SIZE-1));
    core::arch::asm!("mov cr3, {}", in(reg) cr3, options(nostack, preserves_flags));
}

pub unsafe fn active_root_frame() -> usize {
    read_cr3()
}

pub unsafe fn switch_to_root_frame(root_frame: usize) {
    if sync_kernel_half_into(root_frame).is_err() {
        panic!("VMM canonical kernel root is unavailable during address-space switch");
    }
    write_cr3(root_frame);
}
/// Смещение HHDM (higher-half direct map) задаётся один раз при загрузке и
/// затем только читается на горячих путях (`phys_to_virt`). Атомик убирает
/// `static mut` без накладных расходов относительно прежнего сырого доступа.
static HHDM_OFFSET: AtomicU64 = AtomicU64::new(0);
static KERNEL_ROOT_FRAME: AtomicUsize = AtomicUsize::new(UNINITIALIZED_ROOT);

/// MMIO extent state and canonical kernel mapping publication share this lock.
/// Root copies never race kernel table writes; NMI invalidation takes no lock.
struct MmioState {
    free_ranges: [MmioRange; MAX_MMIO_RANGES],
    free_count: usize,
    allocations: [MmioRange; MAX_MMIO_RANGES],
    allocation_count: usize,
}

static MMIO_STATE:SpinLock<MmioState>=SpinLock::new(MmioState {
    free_ranges:[MmioRange::EMPTY;MAX_MMIO_RANGES],free_count:0,
    allocations:[MmioRange::EMPTY;MAX_MMIO_RANGES],allocation_count:0,
});

pub fn init() {
    super::serial_write("[VMM] START\r\n");
    let active_root = unsafe { read_cr3() };
    if KERNEL_ROOT_FRAME
        .compare_exchange(
            UNINITIALIZED_ROOT,
            active_root,
            Ordering::AcqRel,
            Ordering::Acquire,
        )
        .is_err()
    {
        super::serial_write("[VMM] canonical kernel root already initialized\r\n");
    }
    unsafe {
        let mut state = MMIO_STATE.lock();
        // Reserve the shared MMIO PML4 hierarchy before the first user root is
        // copied. Later leaf mappings remain visible in every active root.
        let root=page_table_from_phys(PhysicalAddress(active_root));
        assert!(ensure_kernel_table(root.get_entry((KERNEL_MMIO_BASE>>39)&0x1ff)).is_some(),"shared kernel MMIO hierarchy");
        state.free_ranges[0] = MmioRange {
            start: KERNEL_MMIO_BASE,
            length: KERNEL_MMIO_SIZE,
        };
        state.free_count = 1;
        state.allocation_count = 0;
    }
    super::tlb::publish_root(active_root);
    super::serial_write("[VMM] OK\r\n");
}

pub fn set_hhdm_offset(offset: u64) {
    HHDM_OFFSET.store(offset, Ordering::Relaxed);
}

pub fn get_hhdm_offset() -> u64 {
    HHDM_OFFSET.load(Ordering::Relaxed)
}

pub fn phys_to_virt(phys: usize) -> usize {
    phys + (HHDM_OFFSET.load(Ordering::Relaxed) as usize)
}

pub fn virt_to_phys(virt: usize) -> usize {
    virt - (HHDM_OFFSET.load(Ordering::Relaxed) as usize)
}

pub fn map_mmio_region(phys: usize, length: usize) -> Option<usize> {
    map_device_region(phys, length, PageFlags::NO_CACHE | PageFlags::WRITE_THROUGH)
}

/// Firmware tables reside in immutable RAM/ROM, not device register space.
/// Preserve any HHDM alias's PAT/cache bits; otherwise use normal RAM caching.
pub(crate) fn map_firmware_region(phys: usize, length: usize) -> Option<usize> {
    let cache=mapped_cache_type(phys_to_virt(phys)).unwrap_or(PageFlags::empty());
    map_device_region(phys,length,cache)
}
fn mapped_cache_type(reference:usize)->Option<PageFlags> {
    let _mappings=MMIO_STATE.lock();
    let mut table_phys=KERNEL_ROOT_FRAME.load(Ordering::Acquire);
    if table_phys==UNINITIALIZED_ROOT {return None;}
    for shift in [39,30,21,12] {
        let entry=unsafe {page_table_from_phys(PhysicalAddress(table_phys))}.get_entry((reference>>shift)&0x1ff);
        if !entry.flags().contains(PageFlags::PRESENT) {return None;}
        if shift==12 || (shift!=39 && entry.flags().contains(PageFlags::HUGE)) {
            let bits=entry.load();
            let pat=if shift==12 {bits&(1<<7)} else {(bits&(1<<12))>>5};
            return Some(PageFlags::from_bits_retain((bits&((1<<3)|(1<<4)))|pat));
        }
        table_phys=entry.addr().as_usize();
    }
    None
}

/// Verify the existing kernel boot mapping really covers an exact device
/// aperture. No new mapping, no HHDM arithmetic guess, and no user-accessible
/// or read-only leaf is accepted. MMIO publication is serialized while walking
/// the actual kernel page tables (including firmware large-page mappings).
#[cfg(feature = "private-g3-virgl")]
pub(crate) fn kernel_writable_mapping_matches(mut virtual_address: usize, mut physical: usize, bytes: usize) -> bool {
    if bytes == 0 || virtual_address < 0xffff_8000_0000_0000 || physical.checked_add(bytes).is_none() {
        return false;
    }
    let Some(end) = virtual_address.checked_add(bytes) else { return false; };
    let _mappings = MMIO_STATE.lock();
    let root = KERNEL_ROOT_FRAME.load(Ordering::Acquire);
    if root == UNINITIALIZED_ROOT { return false; }
    while virtual_address < end {
        let mut table = root;
        let mut all_user = true;
        let mut step = 0;
        for shift in [39, 30, 21, 12] {
            let entry = unsafe { page_table_from_phys(PhysicalAddress(table)) }
                .get_entry((virtual_address >> shift) & 0x1ff).load();
            if entry & (PageFlags::PRESENT | PageFlags::WRITABLE).bits()
                != (PageFlags::PRESENT | PageFlags::WRITABLE).bits() {
                return false;
            }
            all_user &= entry & PageFlags::USER.bits() != 0;
            let huge = entry & PageFlags::HUGE.bits() != 0;
            if shift == 39 && huge { return false; }
            if shift == 12 || huge {
                let size = 1usize << shift;
                let offset = virtual_address & (size - 1);
                let base = ((entry & PTE_ADDR_MASK) as usize) & !(size - 1);
                // The large-page PAT bit is removed by the base alignment.
                if all_user || base.checked_add(offset) != Some(physical) { return false; }
                step = (size - offset).min(end - virtual_address);
                break;
            }
            table = (entry & PTE_ADDR_MASK) as usize;
            if table == 0 { return false; }
        }
        if step == 0 { return false; }
        virtual_address += step;
        physical += step;
    }
    true
}

/// Extend a framebuffer with the same PAT/cache type as its boot mapping.
/// Matching aliases is essential: register MMIO uses UC, but framebuffer writes
/// need the bootloader's framebuffer cache type (normally write combining).
pub fn map_framebuffer_region(phys: usize, length: usize, reference: usize) -> Option<usize> {
    // Bit 7 is PAT in a 4 KiB leaf PTE, not the huge-page bit.
    map_device_region(phys,length,mapped_cache_type(reference)?)
}

fn map_device_region(phys: usize, length: usize, cache: PageFlags) -> Option<usize> {
    if length == 0 {
        return None;
    }

    let phys_start = phys & !(PAGE_SIZE - 1);
    let phys_offset = phys.saturating_sub(phys_start);
    let map_length = align_up(phys_offset.checked_add(length)?, PAGE_SIZE)?;

    let root_frame = KERNEL_ROOT_FRAME.load(Ordering::Acquire);
    if root_frame == UNINITIALIZED_ROOT {
        return None;
    }

    let mut mappings=MMIO_STATE.lock();
    let virt_start = unsafe { allocate_mmio_range(&mut mappings,map_length) };
    let Some(virt_start) = virt_start else {
        return None;
    };
    let mut offset = 0usize;
    while offset < map_length {
        let mapped = unsafe {
            map_kernel_page(
                root_frame,
                virt_start + offset,
                phys_start + offset,
                PageFlags::WRITABLE | cache | PageFlags::NO_EXECUTE,
            )
        };
        if mapped.is_none() {
            let mut rollback = 0usize;
            while rollback < offset {
                unsafe { unmap_kernel_page(root_frame, virt_start + rollback) };
                rollback += PAGE_SIZE;
            }
            unsafe { release_mmio_range(&mut mappings,virt_start, map_length) };
                return None;
        }
        offset += PAGE_SIZE;
    }

    unsafe {
        let active_root = active_root_frame();
        if sync_kernel_half_locked(active_root).is_err() {
            let mut rollback = 0usize;
            while rollback < map_length {
                unmap_kernel_page(root_frame, virt_start + rollback);
                rollback += PAGE_SIZE;
            }
            release_mmio_range(&mut mappings,virt_start, map_length);
                return None;
        }
        // Reloading CR3 invalidates stale translations after installing a new
        // shared kernel hierarchy in the currently active address space.
        write_cr3(active_root);
    }

    Some(virt_start + phys_offset)
}

/// Unmaps an MMIO allocation previously returned by [`map_mmio_region`] and
/// returns its virtual extent to the coalescing allocator.
pub fn unmap_mmio_region(virt: usize, length: usize) -> bool {
    if length == 0 {
        return false;
    }
    let virt_start = virt & !(PAGE_SIZE - 1);
    let virt_offset = virt - virt_start;
    let Some(map_length) = virt_offset
        .checked_add(length)
        .and_then(|value| align_up(value, PAGE_SIZE))
    else {
        return false;
    };

    let mut mappings=MMIO_STATE.lock();
    let allocation_exists = {
        let state = &*mappings;
        (0..state.allocation_count).any(|index| {
            state.allocations[index].start == virt_start
                && state.allocations[index].length == map_length
        })
    };
    if !allocation_exists {
        return false;
    }

    let root_frame = KERNEL_ROOT_FRAME.load(Ordering::Acquire);
    let mut offset = 0usize;
    while offset < map_length {
        unsafe { unmap_kernel_page(root_frame, virt_start + offset) };
        offset += PAGE_SIZE;
    }
    unsafe { release_mmio_range(&mut mappings,virt_start, map_length) };

    unsafe {
        let active_root = active_root_frame();
        let _ = sync_kernel_half_locked(active_root);
        write_cr3(active_root);
    }
    true
}

unsafe fn allocate_mmio_range(state:&mut MmioState,length: usize) -> Option<usize> {
    if state.allocation_count >= MAX_MMIO_RANGES {
        return None;
    }
    let index = (0..state.free_count).find(|index| state.free_ranges[*index].length >= length)?;
    let start = state.free_ranges[index].start;
    state.free_ranges[index].start += length;
    state.free_ranges[index].length -= length;
    if state.free_ranges[index].length == 0 {
        let mut cursor = index;
        while cursor + 1 < state.free_count {
            state.free_ranges[cursor] = state.free_ranges[cursor + 1];
            cursor += 1;
        }
        state.free_count -= 1;
        state.free_ranges[state.free_count] = MmioRange::EMPTY;
    }
    state.allocations[state.allocation_count] = MmioRange { start, length };
    state.allocation_count += 1;
    Some(start)
}

unsafe fn release_mmio_range(state:&mut MmioState,start: usize, length: usize) {
    let Some(allocation_index) = (0..state.allocation_count).find(|index| {
        state.allocations[*index].start == start && state.allocations[*index].length == length
    }) else {
        return;
    };
    let mut cursor = allocation_index;
    while cursor + 1 < state.allocation_count {
        state.allocations[cursor] = state.allocations[cursor + 1];
        cursor += 1;
    }
    state.allocation_count -= 1;
    state.allocations[state.allocation_count] = MmioRange::EMPTY;

    if state.free_count >= MAX_MMIO_RANGES {
        return;
    }
    let insert_at = (0..state.free_count)
        .find(|index| state.free_ranges[*index].start > start)
        .unwrap_or(state.free_count);
    let mut move_index = state.free_count;
    while move_index > insert_at {
        state.free_ranges[move_index] = state.free_ranges[move_index - 1];
        move_index -= 1;
    }
    state.free_ranges[insert_at] = MmioRange { start, length };
    state.free_count += 1;

    let mut index = 0usize;
    while index + 1 < state.free_count {
        let current_end = state.free_ranges[index].start + state.free_ranges[index].length;
        if current_end == state.free_ranges[index + 1].start {
            state.free_ranges[index].length += state.free_ranges[index + 1].length;
            let mut shift = index + 1;
            while shift + 1 < state.free_count {
                state.free_ranges[shift] = state.free_ranges[shift + 1];
                shift += 1;
            }
            state.free_count -= 1;
            state.free_ranges[state.free_count] = MmioRange::EMPTY;
        } else {
            index += 1;
        }
    }
}

unsafe fn map_kernel_page(
    root_frame: usize,
    virt: usize,
    phys: usize,
    flags: PageFlags,
) -> Option<()> {
    if (virt & (PAGE_SIZE - 1)) != 0 || (phys & (PAGE_SIZE - 1)) != 0 {
        return None;
    }

    let root = page_table_from_phys(PhysicalAddress(root_frame));
    let p4 = (virt >> 39) & 0x1FF;
    let p3 = (virt >> 30) & 0x1FF;
    let p2 = (virt >> 21) & 0x1FF;
    let p1 = (virt >> 12) & 0x1FF;

    let p3_table = ensure_kernel_table(root.get_entry(p4))?;
    let p2_table = ensure_kernel_table(p3_table.get_entry(p3))?;
    let p1_table = ensure_kernel_table(p2_table.get_entry(p2))?;
    p1_table
        .get_entry(p1)
        .set(PhysicalAddress(phys), flags | PageFlags::PRESENT);

    Some(())
}

unsafe fn unmap_kernel_page(root_frame: usize, virt: usize) {
    let root = page_table_from_phys(PhysicalAddress(root_frame));
    let p4 = root.get_entry((virt >> 39) & 0x1FF);
    if p4.is_unused() || p4.flags().contains(PageFlags::HUGE) {
        return;
    }
    let p3_table = page_table_from_phys(p4.addr());
    let p3 = p3_table.get_entry((virt >> 30) & 0x1FF);
    if p3.is_unused() || p3.flags().contains(PageFlags::HUGE) {
        return;
    }
    let p2_table = page_table_from_phys(p3.addr());
    let p2 = p2_table.get_entry((virt >> 21) & 0x1FF);
    if p2.is_unused() || p2.flags().contains(PageFlags::HUGE) {
        return;
    }
    let p1_table = page_table_from_phys(p2.addr());
    p1_table.get_entry((virt >> 12) & 0x1FF).set_unused();
    flush_page(virt);
    super::tlb::invalidate_kernel(virt);
}

unsafe fn ensure_kernel_table(entry: &PageTableEntry) -> Option<&'static PageTable> {
    if !entry.is_unused() {
        if entry.flags().contains(PageFlags::HUGE) {
            return None;
        }
        return Some(page_table_from_phys(entry.addr()));
    }

    let pmm = get_pmm()?;
    let frame = pmm.alloc_frame()?;
    let table = page_table_from_phys(frame);
    table.zero();
    entry.set(frame, PageFlags::PRESENT | PageFlags::WRITABLE);
    Some(table)
}

fn align_up(value: usize, align: usize) -> Option<usize> {
    if align == 0 || !align.is_power_of_two() {
        return None;
    }
    value.checked_add(align - 1).map(|v| v & !(align - 1))
}

pub fn map_vga_buffer() -> *mut u16 {
    let vga_phys = 0xB8000usize;
    vga_phys as *mut u16
}
