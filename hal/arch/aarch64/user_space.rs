//! Private, owned AArch64 address spaces. Kernel MMIO lives only in the boot
//! root. The user root is never active while its tables are mutated or freed.
use super::mmu::{Mmu, UserAccess};
use crate::{
    elf_decoder::{StaticImagePlan, PF_R, PF_W, PF_X},
    pmm_pool::PhysicalMemoryManager,
    user_vm::{UserBounds, UserOperation, PAGE_SIZE},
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
        let len = range.end.checked_sub(range.start)?;
        if len == 0
            || len > MAX_IMAGE_BYTES
            || !USER_MAP.page_range(range.start, range.end)
            || range.start < STACK_START && GUARD_START < range.end
            || range.start < STACK_TOP && STACK_START < range.end && access != UserAccess::ReadWrite
            || initial_va < range.start
            || initial_va.checked_add(bytes.len())? > range.end
            || (range.clone().step_by(PAGE_SIZE)).any(|page| self.page(page).is_some())
        {
            return None;
        }
        let mut end = range.start;
        while end < range.end {
            if self.tree.map_user(end, access).is_none() {
                self.rollback(range.start..end);
                return None;
            }
            end += PAGE_SIZE;
        }
        let result = (|| {
            self.write_initial(initial_va, bytes)?;
            if access == UserAccess::ReadExecute {
                for page in range.clone().step_by(PAGE_SIZE) {
                    self.tree.sync_user_code(page)?;
                }
            }
            Some(())
        })();
        if result.is_none() {
            self.rollback(range);
        }
        result
    }

    fn rollback(&mut self, range: Range<usize>) {
        for page in range.step_by(PAGE_SIZE) {
            self.tree
                .unmap_user(page)
                .expect("owned user rollback page");
        }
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
