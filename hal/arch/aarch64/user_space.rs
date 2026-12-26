//! Private, owned AArch64 address spaces. Kernel MMIO lives only in the boot
//! root. The user root is never active while its tables are mutated or freed.
use super::mmu::{Mmu, UserAccess};
use crate::{
    elf_decoder::{StaticImagePlan, PF_R, PF_W, PF_X},
    pmm_pool::PhysicalMemoryManager,
    user_vm::{
        ChangedPages, RangeRequirement, UserBounds, UserOperation, UserPageRange, PAGE_SIZE,
    },
};
use core::{ops::Range, ptr};

pub(super) const USER_START: usize = 0x20_0000;
pub(super) use crate::user_vm::USER_END;
const USER_MAP: UserBounds = UserBounds::new(USER_START);
pub(super) const STACK_TOP: usize = 0x0000_7fff_ffff_f000;
pub(super) const STACK_START: usize = STACK_TOP - 0x10000;
pub(super) const GUARD_START: usize = STACK_START - PAGE_SIZE;
pub(super) const MAX_IMAGE_BYTES: usize = 32 * 1024 * 1024;

pub(super) struct UserAddressSpace<'a> {
    tree: Mmu<'a>,
}

impl<'a> UserAddressSpace<'a> {
    /// Caller owns EL1 and the boot physical manager; all translation backing
    /// is mapped normal RAM. This root is not yet a running process.
    pub(super) unsafe fn new(pool: &'a PhysicalMemoryManager, hhdm: usize) -> Option<Self> {
        Some(Self {
            tree: Mmu::new(pool, hhdm)?,
        })
    }
    pub(super) fn root(&self) -> usize {
        self.tree.root()
    }
    pub(super) fn page(&self, va: usize) -> Option<(usize, UserAccess)> {
        if !USER_MAP.contains(va) {
            return None;
        }
        self.tree.user_page(va)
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
            || initial_va < pages.start()
            || initial_va.checked_add(bytes.len())? > pages.end()
            || !self.tree.can_edit_user()
        {
            return None;
        }
        pages.preflight(RangeRequirement::Vacant, |page| self.tree.user_state(page))?;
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
            self.tree
                .unmap_user(page)
                .expect("owned user rollback page");
        }
    }

    /// Strict private user protection: all pages must have this root as
    /// backing owner; mixed/vacant ranges and non-RW stack changes fail
    /// before the first descriptor is touched. ARM PROT_NONE and borrowed
    /// user mappings are still not admitted by this bootstrap profile.
    pub(super) fn protect_region(
        &mut self,
        range: Range<usize>,
        access: UserAccess,
    ) -> Option<usize> {
        let pages = Self::checked_region(range)?;
        if !self.tree.can_edit_user() || !Self::stack_permission(pages, access) {
            return None;
        }
        pages.preflight(RangeRequirement::Owned, |page| self.tree.user_state(page))?;
        // RX cache maintenance is fallible; perform it for every target page
        // before any mutation. The actual descriptor commit allocates nothing.
        if access == UserAccess::ReadExecute {
            for page in pages.pages() {
                self.tree.prepare_user_exec(page)?;
            }
        }
        let mut changed = ChangedPages::default();
        for page in pages.pages() {
            // All pages were preflighted and any RX cache synchronization
            // completed before edits; sole ownership excludes concurrent walks.
            if unsafe { self.tree.protect_user_page(page, access) }
                .expect("preflighted inactive owned user leaf")
            {
                changed.add(page);
            }
        }
        Some(changed.count())
    }

    /// Unmap only a complete owned region. The caller cannot accidentally
    /// discard a prefix when a later page is absent or foreign.
    pub(super) fn unmap_region(&mut self, range: Range<usize>) -> Option<usize> {
        let pages = Self::checked_region(range)?;
        if !self.tree.can_edit_user() {
            return None;
        }
        pages.preflight(RangeRequirement::Owned, |page| self.tree.user_state(page))?;
        self.rollback(pages);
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
        unsafe {
            self.tree.destroy_user();
        }
    }
}
