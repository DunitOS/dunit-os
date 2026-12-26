//! Private AArch64 address spaces with retained owned/borrowed backing. Kernel MMIO lives only in the boot
//! root. The user root is never active while its tables are mutated or freed.
use super::{lazy_fault::{lower_translation_fault, FaultAccess}, mmu::{Mmu, UserAccess}};
use crate::{
    elf_decoder::{StaticImagePlan, PF_R, PF_W, PF_X},
    pmm_pool::{PhysicalMemoryManager, SharedBacking},
    user_vm::{
        ChangedPages, FrameOwnership, MappingState, RangeRequirement, UserBounds, UserOperation,
        UserPageRange, PAGE_SIZE,
    },
};
use alloc::{sync::Arc, vec::Vec};
use core::{ops::Range, ptr};

pub(super) const USER_START: usize = 0x20_0000;
pub(super) use crate::user_vm::USER_END;
const USER_MAP: UserBounds = UserBounds::new(USER_START);
pub(super) const STACK_TOP: usize = 0x0000_7fff_ffff_f000;
pub(super) const STACK_START: usize = STACK_TOP - 0x10000;
pub(super) const GUARD_START: usize = STACK_START - PAGE_SIZE;
pub(super) const MAX_IMAGE_BYTES: usize = 32 * 1024 * 1024;

/// The actual backing pin, retained by the address-space owner until the
/// borrowed leaf and its translations are retired. The initial local
/// permission is a ceiling; nobody may use this private API to gain a
/// writable or executable alias beyond what was admitted.
struct BorrowedPage<'a> {
    va: usize,
    frame_index: usize,
    backing: Arc<SharedBacking<'a>>,
    writable: bool,
}
impl BorrowedPage<'_> {
    fn permits(&self, access: UserAccess) -> bool {
        match access {
            UserAccess::NoAccess | UserAccess::ReadOnly => true,
            UserAccess::ReadWrite => self.writable,
            UserAccess::ReadExecute => false,
        }
    }
}

pub(super) struct UserAddressSpace<'a> {
    tree: Mmu<'a>,
    borrowed: Vec<BorrowedPage<'a>>,
}

impl<'a> UserAddressSpace<'a> {
    /// Caller owns EL1 and the boot physical manager; all translation backing
    /// is mapped normal RAM. This root is not yet a running process.
    pub(super) unsafe fn new(pool: &'a PhysicalMemoryManager, hhdm: usize) -> Option<Self> {
        Some(Self {
            tree: Mmu::new(pool, hhdm)?,
            borrowed: Vec::new(),
        })
    }
    pub(super) fn root(&self) -> usize {
        self.tree.root()
    }
    pub(super) fn page(&self, va: usize) -> Option<(usize, UserAccess)> {
        if !USER_MAP.contains(va) {
            return None;
        }
        self.state(va)?;
        self.tree.user_page(va)
    }

    fn pin_index(&self, va: usize) -> Option<usize> {
        let page = va & !(PAGE_SIZE - 1);
        // Sorted VA index: read-only range preflight never performs a
        // linear scan for each page, even with many retained pins.
        self.borrowed.binary_search_by_key(&page, |pin| pin.va).ok()
    }

    /// Check hardware descriptor ownership against the actual retained
    /// backing pin. A foreign or mismatched descriptor is never accepted
    /// as a vacant/accessible page by preflight.
    fn state(&self, va: usize) -> Option<MappingState> {
        let state = self.tree.user_state(va)?;
        match state {
            MappingState::Vacant | MappingState::Reserved | MappingState::Mapped(FrameOwnership::Owned) => {
                if self.pin_index(va).is_some() {
                    return None;
                }
            }
            MappingState::Mapped(FrameOwnership::Borrowed) => {
                let (phys, _) = self.tree.user_page(va)?;
                let pin = &self.borrowed[self.pin_index(va)?];
                if pin.backing.frames().get(pin.frame_index)?.as_usize() != phys {
                    return None;
                }
            }
        }
        Some(state)
    }

    /// Prepare one privately allocated normal-RAM backing with the same
    /// final-owner lifetime as x86 shared frames. This does not register a
    /// capability or grant any new public service.
    pub(super) fn new_shared_page(&self) -> Option<Arc<SharedBacking<'a>>> {
        if !self.tree.can_edit_user() {
            return None;
        }
        let mut backing = Arc::try_new(SharedBacking::empty(self.tree.pool())).ok()?;
        let owner = Arc::get_mut(&mut backing)?;
        owner.try_reserve_exact(1).ok()?;
        let frame = self.tree.allocate_backing_frame()?;
        unsafe { owner.push_allocated(frame.commit()) };
        Some(backing)
    }

    /// Borrow a normal page owned by a real Arc backing. Reserve metadata
    /// and retain the pin before publishing a valid PTE. A failed native
    /// map never installs the pin; it drops locally on return.
    pub(super) fn map_borrowed_page(
        &mut self,
        va: usize,
        backing: &Arc<SharedBacking<'a>>,
        frame_index: usize,
        access: UserAccess,
    ) -> Option<()> {
        let range = Self::checked_region(va..va.checked_add(PAGE_SIZE)?)?;
        if !self.tree.can_edit_user()
            || (STACK_START..STACK_TOP).contains(&va)
            || !matches!(access, UserAccess::ReadOnly | UserAccess::ReadWrite)
            || !backing.belongs_to(self.tree.pool())
        {
            return None;
        }
        range.preflight(RangeRequirement::Vacant, |page| self.state(page))?;
        let frame = backing.frames().get(frame_index)?.as_usize();
        let position = self.borrowed.binary_search_by_key(&va, |pin| pin.va).err()?;
        self.borrowed.try_reserve(1).ok()?;
        let pin = BorrowedPage {
            va,
            frame_index,
            backing: Arc::clone(backing),
            writable: access == UserAccess::ReadWrite,
        };
        unsafe {
            self.tree.map_borrowed_user(va, frame, access)?;
        }
        self.borrowed.insert(position, pin);
        Some(())
    }

    fn checked_region(range: Range<usize>) -> Option<UserPageRange> {
        let pages = USER_MAP.checked_pages(range.start, range.end)?;
        if pages.len() == 0
            || pages.len() > MAX_IMAGE_BYTES
            || pages.start() < STACK_START && GUARD_START < pages.end()
        {
            return None;
        }
        Some(pages)
    }

    fn stack_permission(range: UserPageRange, access: UserAccess) -> bool {
        !(range.start() < STACK_TOP && STACK_START < range.end()) || access == UserAccess::ReadWrite
    }

    /// Frame-less lazy reservations admit only data (RO or RW/NX), outside
    /// the fixed stack/guard. No public mmap policy is implied. Reserve all
    /// intermediate tables transactionally; a fault, not this call, owns RAM.
    pub(super) fn reserve_lazy_region(&mut self, range: Range<usize>, access: UserAccess) -> Option<()> {
        let pages = Self::checked_region(range)?;
        if pages.start() < STACK_TOP && STACK_START < pages.end()
            || !self.tree.can_edit_user()
            || !matches!(access, UserAccess::ReadOnly | UserAccess::ReadWrite)
        {
            return None;
        }
        pages.preflight(RangeRequirement::Vacant, |page| self.state(page))?;
        pages.populate(
            self,
            |space, page| space.tree.reserve_lazy(page, access).ok_or(()),
            |space, prefix| {
                for page in prefix.pages() {
                    assert_eq!(space.state(page), Some(MappingState::Reserved));
                    space.tree.unmap_user(page).expect("owned reservation rollback");
                }
            },
        ).ok()
    }

    pub(super) fn reservation_access(&self, va: usize) -> Option<UserAccess> {
        if !USER_MAP.contains(va) || self.state(va)? != MappingState::Reserved {
            return None;
        }
        self.tree.reservation_access(va)
    }

    /// Resolve only a genuine lower-EL data translation fault on a private,
    /// frame-less reservation. The caller owns the returned, inactive root,
    /// trusted exception registers and bounded continuation. No permission,
    /// execute, guard, retained PROT_NONE or foreign-root fault is repaired.
    /// Returning None must never authorize retry of the faulting instruction.
    pub(super) fn resolve_lazy_fault(&mut self, esr: u64, spsr: u64, far: u64) -> Option<usize> {
        let (va, operation) = lower_translation_fault(esr, spsr, far)?;
        let access = self.reservation_access(va)?;
        if !matches!(access, UserAccess::ReadOnly | UserAccess::ReadWrite)
            || operation == FaultAccess::Write && access != UserAccess::ReadWrite {
            return None;
        }
        let page = va & !(PAGE_SIZE - 1);
        self.tree.resolve_lazy(page, access)
    }

    /// Map an entirely new bounded region. Initial bytes are copied through
    /// the trusted HHDM alias before activation, including RX/RO segments.
    /// No existing page may be replaced or written through this interface.
    pub(super) fn map_region(
        &mut self,
        range: Range<usize>,
        access: UserAccess,
        initial_va: usize,
        bytes: &[u8],
    ) -> Option<()> {
        let pages = Self::checked_region(range)?;
        if !Self::stack_permission(pages, access)
            || (access == UserAccess::NoAccess && !bytes.is_empty())
            || initial_va < pages.start()
            || initial_va.checked_add(bytes.len())? > pages.end()
            || !self.tree.can_edit_user()
        {
            return None;
        }
        pages.preflight(RangeRequirement::Vacant, |page| self.state(page))?;
        pages
            .populate(
                self,
                |space, page| space.tree.map_user(page, access).map(|_| ()).ok_or(()),
                |space, prefix| space.rollback(prefix),
            )
            .ok()?;
        let result = (|| {
            self.write_initial(initial_va, bytes)?;
            if access == UserAccess::ReadExecute {
                for page in pages.pages() {
                    self.tree.sync_user_code(page)?;
                }
            }
            Some(())
        })();
        if result.is_none() {
            self.rollback(pages);
        }
        result
    }

    fn rollback(&mut self, range: UserPageRange) {
        for page in range.pages() {
            assert_eq!(
                self.state(page),
                Some(MappingState::Mapped(FrameOwnership::Owned))
            );
            self.tree
                .unmap_user(page)
                .expect("owned user rollback page");
        }
    }

    /// Full occupied range protection: owned, borrowed, retained PROT_NONE
    /// and frame-less lazy leaves. Guard/hole/foreign, forbidden lazy RX or
    /// borrowed maximum permission escalation fail before the first PTE.
    /// A frame-less page stays frame-less, including inaccessible protection.
    pub(super) fn protect_region(
        &mut self,
        range: Range<usize>,
        access: UserAccess,
    ) -> Option<usize> {
        let pages = Self::checked_region(range)?;
        if !self.tree.can_edit_user() || !Self::stack_permission(pages, access) {
            return None;
        }
        pages.preflight(RangeRequirement::Occupied, |page| self.state(page))?;
        for page in pages.pages() {
            if self.reservation_access(page).is_some() && access == UserAccess::ReadExecute {
                return None;
            }
            if let Some(index) = self.pin_index(page) {
                if !self.borrowed[index].permits(access) {
                    return None;
                }
            }
        }
        // RX cache maintenance is fallible; perform it for every target page
        // before any mutation. The actual descriptor commit allocates nothing.
        if access == UserAccess::ReadExecute {
            for page in pages.pages() {
                self.tree.prepare_user_exec(page)?;
            }
        }
        let mut changed = ChangedPages::default();
        for page in pages.pages() {
            if unsafe { self.tree.protect_user_page(page, access) }
                .expect("preflighted inactive user leaf")
            {
                changed.add(page);
            }
        }
        Some(changed.count())
    }

    /// Unmap only a complete occupied region, including frame-less reservations.
    /// A borrowed page's pin is released
    /// only after its leaf/translation and intermediate tables are retired.
    pub(super) fn unmap_region(&mut self, range: Range<usize>) -> Option<usize> {
        let pages = Self::checked_region(range)?;
        if !self.tree.can_edit_user() {
            return None;
        }
        pages.preflight(RangeRequirement::Occupied, |page| self.state(page))?;
        for page in pages.pages() {
            self.tree
                .unmap_user(page)
                .expect("preflighted inactive user unmap");
        }
        // Every leaf and translation in this range is retired before any
        // corresponding external frame pin drops. One stable compaction
        // retains unrelated pins and avoids repeated shifting/removal.
        self.borrowed.retain(|pin| pin.va < pages.start() || pin.va >= pages.end());
        Some(pages.len() / PAGE_SIZE)
    }

    pub(super) fn map_stack(&mut self) -> Option<()> {
        self.map_region(
            STACK_START..STACK_TOP,
            UserAccess::ReadWrite,
            STACK_START,
            &[],
        )
    }

    fn write_initial(&mut self, mut va: usize, mut data: &[u8]) -> Option<()> {
        while !data.is_empty() {
            let (dst, _) = self.tree.user_direct(va)?;
            let n = data.len().min(PAGE_SIZE - (va & (PAGE_SIZE - 1)));
            unsafe { ptr::copy(data.as_ptr(), dst, n) };
            va += n;
            data = &data[n..];
        }
        Some(())
    }

    /// Validate every spanned user page, not merely the endpoints. This
    /// happens before copying anything, so holes/read-only pages cannot
    /// cause a partially completed write. No user pointer is dereferenced.
    fn validate_copy(&self, va: usize, len: usize, write: bool) -> Option<()> {
        let span = USER_MAP.span(va, len)?;
        let operation = if write {
            UserOperation::Write
        } else {
            UserOperation::Read
        };
        for page in span.pages() {
            let (_, access) = self.page(page)?;
            if !access.permissions().allows(operation) {
                return None;
            }
        }
        Some(())
    }

    pub(super) fn copy_to_user(&mut self, va: usize, bytes: &[u8]) -> Option<()> {
        self.validate_copy(va, bytes.len(), true)?;
        self.write_initial(va, bytes)
    }

    pub(super) fn copy_from_user(&self, mut va: usize, mut bytes: &mut [u8]) -> Option<()> {
        self.validate_copy(va, bytes.len(), false)?;
        while !bytes.is_empty() {
            let (src, _) = self.tree.user_direct(va)?;
            let n = bytes.len().min(PAGE_SIZE - (va & (PAGE_SIZE - 1)));
            unsafe { ptr::copy(src, bytes.as_mut_ptr(), n) };
            va += n;
            bytes = &mut bytes[n..];
        }
        Some(())
    }

    /// Private AP qualification, unpublished immutable user root only.
    /// Clean the actual table tree and two owned data aliases before any
    /// remote CPU can translate it. No general cross-core mutation API.
    #[cfg(feature = "arm-secondary-el0-probe")]
    pub(super) fn clean_ap_fixture(&self, pages: [usize; 2], mut clean: impl FnMut(usize, usize, bool) -> Option<()>) -> Option<()> {
        if pages[0] == pages[1] || !self.tree.can_edit_user() || !self.borrowed.is_empty() {
            return None;
        }
        self.tree.clean_secondary_tables(|va,n| clean(va,n,true))?;
        for page in pages {
            let (va, _) = self.tree.user_direct(page)?;
            clean(va as usize, PAGE_SIZE, true)?;
            clean(va as usize, PAGE_SIZE, false)?;
        }
        Some(())
    }

    /// A sealed parser plan, not untrusted ELF arithmetic in the VM layer.
    /// Failure drops the entire unpublished root and all frames; no process,
    /// stack pointer, or entry point can be published early.
    pub(super) unsafe fn load_static(
        pool: &'a PhysicalMemoryManager,
        hhdm: usize,
        plan: &StaticImagePlan<'_>,
    ) -> Option<Self> {
        if plan.stack() != (STACK_START..STACK_TOP)
            || plan.guard() != (GUARD_START..STACK_START)
            || plan.mapped_image_bytes().ok()? > MAX_IMAGE_BYTES
        {
            return None;
        }
        let mut space = Self::new(pool, hhdm)?;
        for segment in plan.segments() {
            let segment = segment.ok()?;
            let access = match segment.flags {
                PF_R => UserAccess::ReadOnly,
                f if f == PF_R | PF_W => UserAccess::ReadWrite,
                f if f == PF_R | PF_X => UserAccess::ReadExecute,
                _ => return None,
            };
            space.map_region(segment.pages, access, segment.start, segment.bytes)?;
        }
        space.map_stack()?;
        if space.page(plan.entry())?.1 != UserAccess::ReadExecute {
            return None;
        }
        Some(space)
    }

    /// Selected root contains no low kernel MMIO. Only masked, high-half
    /// probe code is permitted while active. No actual EL0 entry here.
    pub(super) unsafe fn selected<T>(&self, kernel: &Mmu<'_>, f: impl FnOnce() -> T) -> Option<T> {
        self.tree.selected(kernel, f)
    }
}
impl Drop for UserAddressSpace<'_> {
    fn drop(&mut self) {
        for pin in &self.borrowed {
            assert_eq!(
                self.state(pin.va),
                Some(MappingState::Mapped(FrameOwnership::Borrowed))
            );
        }
        unsafe {
            self.tree.destroy_user();
        }
        // Mmu releases all owned data/table frames but never borrowed RAM.
        // Dropping the pins only here retires the last external backing owner
        // after every translation in this root is gone.
        self.borrowed.clear();
    }
}
