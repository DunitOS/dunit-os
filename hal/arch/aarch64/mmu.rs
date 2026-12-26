//! EL1-owned TTBR0, 4 KiB granules and a four-level walk.
//! Boot owns the sole CPU and masks IRQs. All table/data frames come from the
//! common physical allocator; the firmware TTBR1/HHDM stays intact.
//! The same walker supplies private user roots. No concurrent mapping or
//! ASID allocator exists; selecting roots is explicitly CPU-local.
use crate::{
    boot_frames::PAGE_SIZE,
    pmm_pool::{PendingMappingFrame, PhysicalAddress, PhysicalMemoryManager},
    user_vm::{FrameOwnership, LeafPermissions, MappingState},
};
use core::{arch::asm, marker::PhantomData, ptr};

const DESC_ADDR: u64 = 0x0000_ffff_ffff_f000;
const TABLE: u64 = 3;
const AF: u64 = 1 << 10;
const NG: u64 = 1 << 11;
const PXN: u64 = 1 << 53;
const UXN: u64 = 1 << 54;
const NX: u64 = PXN | UXN;
const EL0_ACCESS: u64 = 1 << 6;
const EL1_RO: u64 = 1 << 7;
const SH_INNER: u64 = 3 << 8;
const SH_OUTER: u64 = 2 << 8;
// Armv8-A standard 4K leaf software-use bits 58:55. An invalid leaf
// has V=0 and hardware ignores its remaining bits; retain only PA and
// ownership marker there, not a valid or executable descriptor.
const SW_BORROWED: u64 = 1 << 55;
const SW_NONPRESENT: u64 = 1 << 56;
// A different invalid software leaf: demand-zero reservation, never a PA.
// Permissions are intended for the eventual normal-RAM user leaf only.
const SW_LAZY: u64 = 1 << 57;
const SW_LAZY_WRITABLE: u64 = 1 << 58;

#[derive(Clone, Copy)]
pub(super) enum Access {
    ReadWrite,
    ReadOnly,
}

/// No representation of writable+executable user pages.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum UserAccess {
    NoAccess,
    ReadOnly,
    ReadWrite,
    ReadExecute,
}

impl UserAccess {
    pub(super) fn permissions(self) -> LeafPermissions {
        LeafPermissions {
            present: self != Self::NoAccess,
            user: true,
            writable: self == Self::ReadWrite,
            executable: self == Self::ReadExecute,
        }
    }

    fn flags(self) -> u64 {
        debug_assert!(self != Self::NoAccess);
        let permissions = self.permissions();
        EL0_ACCESS
            | PXN
            | if permissions.writable { 0 } else { EL1_RO }
            | if permissions.executable { 0 } else { UXN }
    }
}

// A peripheral mapping borrows an MMIO page; it never owns a PMM frame.
#[derive(Clone, Copy)]
enum LeafBacking {
    OwnedRam,
    BorrowedDevice,
    BorrowedUser,
    Reserved,
    #[cfg(feature = "arm-secondary-mmu-probe")]
    BorrowedKernel,
}

#[cfg(feature = "arm-secondary-mmu-probe")]
#[derive(Clone, Copy)]
pub(super) enum SecondaryAccess {
    ReadWrite, ReadExecute, Device,
    #[cfg(feature = "arm-secondary-tlbi-probe")] ReadOnly,
    #[cfg(feature = "arm-secondary-tlbi-probe")] TableControl,
}

pub(super) struct Mmu<'a> {
    pool: &'a PhysicalMemoryManager,
    hhdm: usize,
    root: usize,
    phys_limit: usize,
    device: u64,
    normal: u64,
    tcr: u64,
    active: bool,
    // The page-table owner and local PAR/TLB regime cannot migrate CPUs.
    _cpu_bound: PhantomData<*mut ()>,
}

impl<'a> Mmu<'a> {
    /// Caller is the exclusive boot CPU at EL1, using TTBR1 only for code,
    /// stack and the HHDM. Pool names actual mapped normal RAM.
    pub(super) unsafe fn new(pool: &'a PhysicalMemoryManager, hhdm: usize) -> Option<Self> {
        let tcr: u64;
        let mair: u64;
        let sctlr: u64;
        asm!("mrs {}, TCR_EL1", out(reg) tcr, options(nomem, nostack));
        asm!("mrs {}, MAIR_EL1", out(reg) mair, options(nomem, nostack));
        asm!("mrs {}, SCTLR_EL1", out(reg) sctlr, options(nomem, nostack));
        // No LPA2/52-bit descriptors, alternate granules, or disabled MMU.
        // T0SZ=16, TG0=00, SH0=shareable, both table-walk caches WBWA. Limine v8 may
        // select outer-shareable tables; keep that regime and synchronize with
        // full-system DSB while only the BSP owns the tables.
        if tcr & 0x3f != 16
            || (tcr >> 14) & 3 != 0
            || (tcr >> 59) & 1 != 0
            || !matches!((tcr >> 12) & 3, 2 | 3)
            || (tcr >> 8) & 0xf != 5
            || sctlr & 1 == 0
        {
            return None;
        }
        let bits = *[32, 36, 40, 42, 44, 48].get(((tcr >> 32) & 7) as usize)?;
        let phys_limit = 1usize << bits;
        let device = (0..8).find(|i| (mair >> (8 * i)) & 0xff == 0)? << 2;
        let normal = (0..8).find(|i| (mair >> (8 * i)) & 0xff == 0xff)? << 2;
        let mut mmu = Self {
            pool,
            hhdm,
            root: 0,
            phys_limit,
            device,
            normal,
            tcr,
            active: false,
            _cpu_bound: PhantomData,
        };
        mmu.root = mmu.alloc_zeroed()?;
        Some(mmu)
    }

    pub(super) fn root(&self) -> usize {
        self.root
    }

    fn va_valid(va: usize) -> bool {
        va != 0 && va < 1usize << 48 && va.is_multiple_of(PAGE_SIZE)
    }
    fn pa_valid(&self, pa: usize) -> bool {
        pa < self.phys_limit && pa.is_multiple_of(PAGE_SIZE)
    }
    fn index(va: usize, level: usize) -> usize {
        (va >> (39 - 9 * level)) & 511
    }
    fn direct(&self, phys: usize) -> Option<*mut u64> {
        self.pa_valid(phys).then_some(())?;
        let va = self.hhdm.checked_add(phys)?;
        va.checked_add(PAGE_SIZE - 1)?;
        Some(va as *mut u64)
    }
    fn alloc_zeroed(&self) -> Option<usize> {
        let frame = self.pool.alloc_frame_below(self.phys_limit)?;
        let phys = frame.as_usize();
        let Some(ptr) = self
            .direct(phys)
            .filter(|p| translated(*p as usize, phys, PAGE_SIZE, Probe::El1Write))
        else {
            self.pool.free_frame(frame);
            return None;
        };
        unsafe { ptr::write_bytes(ptr, 0, PAGE_SIZE / 8) };
        Some(phys)
    }
    pub(super) fn pool(&self) -> &'a PhysicalMemoryManager {
        self.pool
    }

    pub(super) fn allocate_backing_frame(&self) -> Option<PendingMappingFrame<'a>> {
        let pa = self.alloc_zeroed()?;
        Some(unsafe { PendingMappingFrame::from_allocated(self.pool, PhysicalAddress(pa)) })
    }

    fn slot(&self, table: usize, va: usize, level: usize) -> Option<*mut u64> {
        Some(unsafe { self.direct(table)?.add(Self::index(va, level)) })
    }
    fn child(&self, entry: u64) -> Option<usize> {
        // Only our own table descriptors, never silently interpret a block
        // or a descriptor with unexpected attributes as a table.
        if entry & !DESC_ADDR != TABLE {
            return None;
        }
        let child = (entry & DESC_ADDR) as usize;
        self.pa_valid(child).then_some(child)
    }

    /// Build all missing levels offline, then publish the complete chain in
    /// one store. On OOM or invalid state no partial walk is published.
    unsafe fn map(&mut self, va: usize, pa: usize, attrs: u64) -> Option<()> {
        self.map_descriptor(va, pa, pa as u64 | attrs | TABLE | AF | NG)
    }

    unsafe fn map_descriptor(&mut self, va: usize, pa: usize, descriptor: u64) -> Option<()> {
        if !Self::va_valid(va)
            || !self.pa_valid(pa)
            || descriptor == 0
            || descriptor & DESC_ADDR != pa as u64
        {
            return None;
        }
        let mut table = self.root;
        for level in 0..3 {
            let slot = self.slot(table, va, level)?;
            let previous = slot.read_volatile();
            if previous == 0 {
                let mut new = [0; 3];
                let count = 3 - level;
                let mut n = 0;
                while n < count {
                    match self.alloc_zeroed() {
                        Some(frame) => {
                            new[n] = frame;
                            n += 1;
                        }
                        None => {
                            for frame in &new[..n] {
                                self.pool.free_frame(PhysicalAddress(*frame));
                            }
                            return None;
                        }
                    }
                }
                // Every allocated frame has already passed direct-map checks.
                for i in 0..count - 1 {
                    self.slot(new[i], va, level + 1 + i)?
                        .write_volatile(new[i + 1] as u64 | TABLE);
                }
                self.slot(new[count - 1], va, 3)?.write_volatile(descriptor);
                asm!("dsb sy", options(nostack));
                slot.write_volatile(new[0] as u64 | TABLE);
                self.invalidate_page(va);
                return Some(());
            }
            table = self.child(previous)?;
        }
        let leaf = self.slot(table, va, 3)?;
        if leaf.read_volatile() != 0 {
            return None;
        }
        leaf.write_volatile(descriptor);
        self.invalidate_page(va);
        Some(())
    }

    /// Allocate a zeroed, exclusively owned data page. No EL0 or executable
    /// mapping is admitted by this boot API.
    pub(super) fn map_ram(&mut self, va: usize, access: Access) -> Option<usize> {
        let flags = match access {
            Access::ReadWrite => 0,
            Access::ReadOnly => EL1_RO,
        };
        self.map_owned(va, self.normal | SH_INNER | flags | NX)
    }

    fn map_owned(&mut self, va: usize, attrs: u64) -> Option<usize> {
        self.map_owned_leaf(va, attrs | TABLE | AF | NG)
    }

    fn map_owned_leaf(&mut self, va: usize, complete_flags: u64) -> Option<usize> {
        if !Self::va_valid(va) {
            return None;
        }
        let reservation = self.allocate_backing_frame()?;
        // Mapping consumes the frame only after publishing this exact leaf.
        let pa = reservation.address().as_usize();
        unsafe { self.map_descriptor(va, pa, pa as u64 | complete_flags)? };
        Some(reservation.commit().as_usize())
    }

    fn user_flags(&self, access: UserAccess, owner: FrameOwnership) -> Option<u64> {
        let borrowed = match owner {
            FrameOwnership::Owned => 0,
            FrameOwnership::Borrowed => SW_BORROWED,
        };
        if access == UserAccess::NoAccess {
            return Some(SW_NONPRESENT | borrowed);
        }
        // Never allow an executable alias of a shared writable frame.
        if owner == FrameOwnership::Borrowed && access == UserAccess::ReadExecute {
            return None;
        }
        Some(self.normal | SH_INNER | TABLE | AF | NG | access.flags() | borrowed)
    }

    pub(super) fn map_user(&mut self, va: usize, access: UserAccess) -> Option<usize> {
        if !self.can_edit_user() {
            return None;
        }
        self.map_owned_leaf(va, self.user_flags(access, FrameOwnership::Owned)?)
    }

    /// The caller must retain a real shared backing pin before and after the
    /// PTE is published. This low-level walker never creates a fake owner.
    pub(super) unsafe fn map_borrowed_user(
        &mut self,
        va: usize,
        phys: usize,
        access: UserAccess,
    ) -> Option<()> {
        if !self.can_edit_user()
            || phys == 0
            || !self.pa_valid(phys)
            || !translated(
                self.direct(phys)? as usize,
                phys,
                PAGE_SIZE,
                Probe::El1Write,
            )
        {
            return None;
        }
        self.map_descriptor(
            va,
            phys,
            phys as u64 | self.user_flags(access, FrameOwnership::Borrowed)?,
        )
    }

    fn lazy_descriptor(access: UserAccess) -> Option<u64> {
        match access {
            UserAccess::ReadOnly => Some(SW_LAZY),
            UserAccess::ReadWrite => Some(SW_LAZY | SW_LAZY_WRITABLE),
            // Protection can keep an occupied reservation inaccessible
            // without materializing RAM. SW_NONPRESENT alone with a PA is
            // backed PROT_NONE; the combination here has no PA.
            UserAccess::NoAccess => Some(SW_LAZY | SW_NONPRESENT),
            UserAccess::ReadExecute => None,
        }
    }

    fn lazy_access(value: u64) -> Option<UserAccess> {
        [UserAccess::NoAccess, UserAccess::ReadOnly, UserAccess::ReadWrite]
            .into_iter().find(|access| Self::lazy_descriptor(*access) == Some(value))
    }

    pub(super) fn reserve_lazy(&mut self, va: usize, access: UserAccess) -> Option<()> {
        if !self.can_edit_user() || !matches!(access, UserAccess::ReadOnly | UserAccess::ReadWrite) {
            return None;
        }
        // Invalid descriptor contains no physical address; only newly
        // allocated intermediate page-table frames are published.
        unsafe { self.map_descriptor(va, 0, Self::lazy_descriptor(access)?) }
    }

    pub(super) fn reservation_access(&self, va: usize) -> Option<UserAccess> {
        Self::lazy_access(self.leaf(va)?)
    }

    /// Allocate a zeroed frame only after identifying the exact inactive
    /// frame-less reservation. The caller has validated the fault direction.
    /// Any failed allocation leaves the old reservation unchanged.
    pub(super) fn resolve_lazy(&mut self, va: usize, access: UserAccess) -> Option<usize> {
        if !self.can_edit_user() || !Self::va_valid(va)
            || !matches!(access, UserAccess::ReadOnly | UserAccess::ReadWrite) {
            return None;
        }
        let slot = self.leaf_slot(va)??;
        let prior = unsafe { slot.read_volatile() };
        if Self::lazy_access(prior)? != access {
            return None;
        }
        let flags = self.user_flags(access, FrameOwnership::Owned)?;
        let frame = self.allocate_backing_frame()?;
        let phys = frame.address().as_usize();
        // Root is exclusively owned/inactive. Publish the exact normal
        // mapping for this reservation, then retire stale invalid walks
        // before any later return/resume into the private root.
        unsafe {
            if slot.read_volatile() != prior {
                return None;
            }
            slot.write_volatile(phys as u64 | flags);
            invalidate_va(va);
        }
        Some(frame.commit().as_usize())
    }

    fn user_leaf(&self, value: u64) -> Option<(usize, UserAccess, FrameOwnership)> {
        let pa = (value & DESC_ADDR) as usize;
        if pa == 0 || !self.pa_valid(pa) {
            return None;
        }
        let attrs = value & !DESC_ADDR;
        let owner = if attrs & SW_BORROWED != 0 {
            FrameOwnership::Borrowed
        } else {
            FrameOwnership::Owned
        };
        let access = [
            UserAccess::NoAccess,
            UserAccess::ReadOnly,
            UserAccess::ReadWrite,
            UserAccess::ReadExecute,
        ]
        .into_iter()
        .find(|p| self.user_flags(*p, owner) == Some(attrs))?;
        Some((pa, access, owner))
    }

    /// Distinguish an absent path from a corrupt descriptor. Some(None)
    /// is an ordinary unmapped leaf; None means the path cannot be walked.
    fn leaf_slot(&self, va: usize) -> Option<Option<*mut u64>> {
        let page = va & !(PAGE_SIZE - 1);
        if !Self::va_valid(page) {
            return None;
        }
        let mut table = self.root;
        for i in 0..3 {
            let entry = unsafe { self.slot(table, page, i)?.read_volatile() };
            if entry == 0 {
                return Some(None);
            }
            table = self.child(entry)?;
        }
        Some(Some(self.slot(table, page, 3)?))
    }

    fn leaf(&self, va: usize) -> Option<u64> {
        Some(match self.leaf_slot(va)? {
            Some(slot) => unsafe { slot.read_volatile() },
            None => 0,
        })
    }

    pub(super) fn user_state(&self, va: usize) -> Option<MappingState> {
        let value = self.leaf(va)?;
        if value == 0 {
            return Some(MappingState::Vacant);
        }
        if Self::lazy_access(value).is_some() {
            return Some(MappingState::Reserved);
        }
        let (_, _, owner) = self.user_leaf(value)?;
        // Nonpresent software leaves still occupy a virtual page.
        Some(MappingState::Mapped(owner))
    }

    pub(super) fn can_edit_user(&self) -> bool {
        !self.active && current_root() != self.root
    }

    /// Retain the same owned/borrowed output PA, or the absence of one for
    /// a frame-less reservation. Change only authorized permissions.
    /// Caller preflights the entire range and executable cache aliases
    /// first. Walk/commit are exclusive and the root is inactive.
    pub(super) unsafe fn protect_user_page(
        &mut self,
        va: usize,
        access: UserAccess,
    ) -> Option<bool> {
        if !self.can_edit_user() || !Self::va_valid(va) {
            return None;
        }
        let slot = self.leaf_slot(va)??;
        let old = unsafe { slot.read_volatile() };
        if let Some(previous) = Self::lazy_access(old) {
            // Both old and new descriptors remain invalid and contain no
            // output PA. No cached valid leaf exists to break; changing
            // software-only permissions cannot grant a hardware access.
            // Root switches and eventual resolution still flush TLBs.
            let descriptor = Self::lazy_descriptor(access)?;
            if previous == access { return Some(false); }
            unsafe {
                slot.write_volatile(descriptor);
                asm!("dsb sy", options(nostack));
            }
            return Some(true);
        }
        let (phys, previous, owner) = self.user_leaf(old)?;
        if previous == access {
            return Some(false);
        }
        let descriptor = phys as u64 | self.user_flags(access, owner)?;
        // Conservative break-before-make even for a permissions-only edit.
        // All previous root selections were retired before this commit.
        unsafe {
            slot.write_volatile(0);
            invalidate_va(va);
            slot.write_volatile(descriptor);
            asm!("dsb sy", "isb", options(nostack));
        }
        Some(true)
    }

    pub(super) fn user_page(&self, va: usize) -> Option<(usize, UserAccess)> {
        let (phys, access, _) = self.user_leaf(self.leaf(va)?)?;
        Some((phys, access))
    }

    pub(super) fn user_direct(&self, va: usize) -> Option<(*mut u8, UserAccess)> {
        let (phys, access) = self.user_page(va)?;
        if !access.permissions().present {
            return None;
        }
        let ptr = self.direct(phys)?.cast::<u8>();
        Some((unsafe { ptr.add(va & (PAGE_SIZE - 1)) }, access))
    }

    pub(super) fn unmap_user(&mut self, va: usize) -> Option<()> {
        if self.active || current_root() == self.root {
            return None;
        }
        let value = self.leaf(va)?;
        if Self::lazy_access(value).is_some() {
            unsafe { self.unmap_leaf(va, 0, LeafBacking::Reserved)?; }
            return Some(());
        }
        let (phys, _, owner) = self.user_leaf(value)?;
        // Trees are inactive and all TLBs were flushed on return to kernel.
        // Before the caller releases a borrowed backing pin, explicitly
        // retire all cached leaf and intermediate translations as well.
        let backing = match owner {
            FrameOwnership::Owned => LeafBacking::OwnedRam,
            FrameOwnership::Borrowed => LeafBacking::BorrowedUser,
        };
        unsafe {
            self.unmap_leaf(va, phys, backing)?;
            if owner == FrameOwnership::Borrowed {
                invalidate_all();
            }
        }
        Some(())
    }

    /// Retire an inactive user-only tree, including every data, intermediate
    /// and root frame. Invalid/foreign descriptors are fatal, not arbitrary
    /// allocator frees. No user mapping exposes page-table memory.
    pub(super) unsafe fn destroy_user(&mut self) {
        assert!(!self.active && current_root() != self.root);
        // All prior root switches invalidate every EL1 translation/ASID.
        invalidate_all();
        self.release_user_table(self.root, 0);
        self.root = 0;
        invalidate_all();
    }

    unsafe fn release_user_table(&self, table: usize, level: usize) {
        let base = self.direct(table).expect("owned user table has no HHDM");
        for i in 0..512 {
            let slot = base.add(i);
            let value = slot.read_volatile();
            if value == 0 {
                continue;
            }
            slot.write_volatile(0);
            if level == 3 {
                if Self::lazy_access(value).is_some() {
                    // A frame-less reservation must never free physical zero.
                    continue;
                }
                let (phys, _, owner) = self.user_leaf(value).expect("foreign user leaf");
                if owner == FrameOwnership::Owned {
                    self.pool.free_frame(PhysicalAddress(phys));
                }
                // The user-space owner's backing Arc remains pinned until
                // this entire inactive root has completed destruction.
            } else {
                let child = self.child(value).expect("foreign user table");
                self.release_user_table(child, level + 1);
            }
        }
        self.pool.free_frame(PhysicalAddress(table));
    }

    /// Activate a private user root only while all exceptions are masked.
    /// Must restore the boot root before touching its low MMIO VA. The
    /// closure cannot mutate the borrowed inactive tree; future EL0 entry
    /// requires a separate vector/scheduler ownership protocol.
    pub(super) unsafe fn selected<T>(&self, kernel: &Mmu<'_>, f: impl FnOnce() -> T) -> Option<T> {
        let daif: u64;
        asm!("mrs {}, daif", out(reg) daif, options(nomem, nostack));
        let old = read_ttbr0();
        if self.active
            || !kernel.active
            || daif & 0x3c0 != 0x3c0
            || current_root() != kernel.root
            || self.root == kernel.root
        {
            return None;
        }
        let _restore = RestoreRoot(old);
        select_root(self.root as u64);
        Some(f())
    }

    /// Publish executable bytes on the inactive user root from the HHDM
    /// write alias. Clean all touched data to PoU and invalidate the local
    /// I-cache including the future user VA alias, then synchronize.
    pub(super) fn sync_user_code(&self, page: usize) -> Option<()> {
        let (phys, access) = self.user_page(page)?;
        if access != UserAccess::ReadExecute || self.active || current_root() == self.root {
            return None;
        }
        self.clean_code_frame(phys)
    }

    /// Prepare an inactive owned page for RX before publishing its new
    /// permissions. Cleaning through HHDM changes no user leaf flags.
    pub(super) fn prepare_user_exec(&self, page: usize) -> Option<()> {
        if !self.can_edit_user() {
            return None;
        }
        let (phys, _) = self.user_page(page)?;
        self.clean_code_frame(phys)
    }

    fn clean_code_frame(&self, phys: usize) -> Option<()> {
        let ctr: u64;
        unsafe {
            asm!("mrs {}, ctr_el0", out(reg) ctr, options(nomem, nostack));
        }
        let line = 4usize << ((ctr >> 16) & 0xf);
        if line > PAGE_SIZE {
            return None;
        }
        let base = self.direct(phys)? as usize;
        for offset in (0..PAGE_SIZE).step_by(line) {
            unsafe {
                asm!("dc cvau, {}", in(reg) base + offset, options(nostack));
            }
        }
        unsafe {
            asm!("dsb sy", "ic iallu", "dsb sy", "isb", options(nostack));
        }
        Some(())
    }

    #[cfg(feature = "arm-secondary-mmu-probe")]
    fn secondary_attrs(&self, access:SecondaryAccess)->u64 {
        match access {
            SecondaryAccess::ReadWrite => self.normal | SH_INNER | NX,
            SecondaryAccess::ReadExecute => self.normal | SH_INNER | EL1_RO | UXN,
            SecondaryAccess::Device => self.device | SH_OUTER | NX,
            #[cfg(feature = "arm-secondary-tlbi-probe")]
            SecondaryAccess::ReadOnly => self.normal | SH_INNER | NX | EL1_RO,
            // Match the actual TTBR walk's normal-WBWA shareability.
            #[cfg(feature = "arm-secondary-tlbi-probe")]
            SecondaryAccess::TableControl => self.normal | ((self.tcr >> 12) & 3) << 8 | NX,
        }
    }

    /// Identify only a previously mapped RO/NX probe leaf, privately
    /// owned by an unpublished AP root. Return table PA/offset and exact
    /// old/new leaf descriptors; no generic remote mapping edit API.
    #[cfg(feature = "arm-secondary-tlbi-probe")]
    pub(super) fn secondary_probe_leaf(&self, va:usize, old:usize, new:usize)
        -> Option<(usize, usize, u64, u64)> {
        if !self.can_edit_user() || old == new || old==0 || new==0
            || !self.pa_valid(old) || !self.pa_valid(new) { return None; }
        let slot=self.leaf_slot(va)??;
        let old_desc=old as u64 | self.secondary_attrs(SecondaryAccess::ReadOnly)|TABLE|AF|NG;
        let new_desc=new as u64 | self.secondary_attrs(SecondaryAccess::ReadOnly)|TABLE|AF|NG;
        if unsafe { slot.read_volatile() } != old_desc {return None;}
        let addr=(slot as usize).checked_sub(self.hhdm)?;
        let table=addr & !(PAGE_SIZE-1);
        let offset=addr & (PAGE_SIZE-1);
        if !self.pa_valid(table) || offset%8!=0 {return None;}
        Some((table,offset,old_desc,new_desc))
    }

    /// Borrow an exclusively retained physical kernel/code/device page in a
    /// private, unpublished AP root. VA is a *walk key* (TTBR1 callers strip
    /// only the sign-extension high 16 bits). No EL0 or writable-executable
    /// leaf is admitted by this closed access enum. Caller owns the physical
    /// backing and must not edit the root while the remote PE can use it.
    #[cfg(feature = "arm-secondary-mmu-probe")]
    pub(super) unsafe fn map_secondary_borrowed(&mut self, va:usize, phys:usize, access:SecondaryAccess)->Option<()> {
        if !self.can_edit_user() || phys==0{return None;}
        self.map(va,phys,self.secondary_attrs(access))
    }
    #[cfg(feature = "arm-secondary-mmu-probe")]
    pub(super) unsafe fn unmap_secondary_borrowed(&mut self, va:usize, phys:usize, access:SecondaryAccess)->Option<()> {
        if !self.can_edit_user(){return None;}
        let expected=phys as u64 | self.secondary_attrs(access)|TABLE|AF|NG;
        if self.leaf(va)?!=expected{return None;}
        self.unmap_leaf(va,phys,LeafBacking::BorrowedKernel)
    }
    /// The one BSP/AP live handshake page: same normal-WBWA,
    /// inner-shareable RW/NX descriptor as the AP alias, never a user map.
    /// The active root borrows RAM still retained by the outer AP owner.
    #[cfg(feature = "arm-secondary-mmu-probe")]
    pub(super) unsafe fn map_secondary_handshake(&mut self,va:usize,phys:usize)->Option<()> {
        if !self.active || current_root()!=self.root || phys==0{return None;}
        self.map(va,phys,self.secondary_attrs(SecondaryAccess::ReadWrite))
    }
    #[cfg(feature = "arm-secondary-mmu-probe")]
    pub(super) unsafe fn unmap_secondary_handshake(&mut self,va:usize,phys:usize)->Option<()> {
        if !self.active || current_root()!=self.root{return None;}
        let expected=phys as u64 | self.secondary_attrs(SecondaryAccess::ReadWrite)|TABLE|AF|NG;
        if self.leaf(va)?!=expected{return None;}
        self.unmap_leaf(va,phys,LeafBacking::BorrowedKernel)
    }
    #[cfg(feature = "arm-secondary-mmu-probe")]
    pub(super) unsafe fn release_empty_secondary_root(&mut self)->Option<()> {
        if !self.can_edit_user() || self.root==0{return None;}
        let base=self.direct(self.root)?;
        if (0..512).any(|i|base.add(i).read_volatile()!=0){return None;}
        self.pool.free_frame(PhysicalAddress(self.root));self.root=0;Some(())
    }
    /// Clean every private translation table to PoC before publishing its
    /// physical root to the MMU/cache-disabled PE. Do not visit leaf data.
    #[cfg(feature = "arm-secondary-mmu-probe")]
    pub(super) fn clean_secondary_tables(&self,mut clean:impl FnMut(usize,usize)->Option<()>)->Option<()> {
        if !self.can_edit_user(){return None;}
        fn visit(tree:&Mmu<'_>,table:usize,level:usize,clean:&mut impl FnMut(usize,usize)->Option<()>)->Option<()> {
            let base=tree.direct(table)?;
            if level<3 {
                for i in 0..512 {
                    let value=unsafe{base.add(i).read_volatile()};
                    if value!=0{visit(tree,tree.child(value)?,level+1,clean)?;}
                }
            }
            clean(base as usize,PAGE_SIZE)
        }
        visit(self,self.root,0,&mut clean)
    }

    /// Map an explicitly validated firmware peripheral page, not RAM. Caller
    /// guarantees a non-overlapping MMIO resource and safe hardware ownership.
    pub(super) unsafe fn map_device(&mut self, va: usize, phys: usize) -> Option<()> {
        self.map(va, phys, self.device | SH_OUTER | NX)
    }

    /// Map an explicitly validated config page with Device memory attributes
    /// and EL1 read-only/NX permissions; it never owns a PMM frame.
    pub(super) unsafe fn map_device_read_only(&mut self, va: usize, phys: usize) -> Option<()> {
        self.map(va, phys, self.device | SH_OUTER | NX | EL1_RO)
    }

    pub(super) unsafe fn unmap_device_read_only(&mut self, va: usize, phys: usize) -> Option<()> {
        let value = self.leaf(va)?;
        if (value & DESC_ADDR) as usize != phys
            || value & !DESC_ADDR != (self.device | SH_OUTER | TABLE | AF | NG | NX | EL1_RO)
        {
            return None;
        }
        self.unmap_leaf(va, phys, LeafBacking::BorrowedDevice)
    }

    /// Retire an owned normal-RAM mapping and any empty descendant tables.
    /// The caller must retire all CPU/device access to the page first.
    pub(super) unsafe fn unmap_ram(&mut self, va: usize) -> Option<()> {
        let value = self.leaf(va)?;
        if value & !DESC_ADDR & !EL1_RO != (self.normal | SH_INNER | TABLE | AF | NG | NX) {
            return None;
        }
        let phys = (value & DESC_ADDR) as usize;
        self.unmap_leaf(va, phys, LeafBacking::OwnedRam)
    }

    unsafe fn unmap_leaf(&mut self, va: usize, phys: usize, backing: LeafBacking) -> Option<()> {
        if !Self::va_valid(va) || !self.pa_valid(phys) {
            return None;
        }
        let mut tables = [self.root; 4];
        for i in 0..3 {
            let entry = self.slot(tables[i], va, i)?.read_volatile();
            tables[i + 1] = self.child(entry)?;
        }
        let leaf = self.slot(tables[3], va, 3)?;
        // Break, flush all ASIDs for this VA (including walk caches), then
        // recycle physical backing. Never change a valid output PA in place.
        leaf.write_volatile(0);
        self.invalidate_page(va);
        if matches!(backing, LeafBacking::OwnedRam) {
            self.pool.free_frame(PhysicalAddress(phys));
        }
        for i in (1..=3).rev() {
            let table = self.direct(tables[i])?;
            if (0..512).any(|n| table.add(n).read_volatile() != 0) {
                break;
            }
            self.slot(tables[i - 1], va, i - 1)?.write_volatile(0);
            // Remove stale intermediate walks before recycling the table.
            if self.active {
                invalidate_all();
            }
            self.pool.free_frame(PhysicalAddress(tables[i]));
        }
        Some(())
    }

    unsafe fn invalidate_page(&self, va: usize) {
        if self.active {
            invalidate_va(va);
        }
    }

    /// The entire running kernel, stack and HHDM must already reside in
    /// TTBR1 and no other CPU use this translation regime.
    pub(super) unsafe fn activate(&mut self) {
        asm!("dsb sy", "msr ttbr0_el1, {}", "isb",
            in(reg) self.root, options(nostack));
        if self.tcr & (1 << 7) != 0 {
            asm!("msr tcr_el1, {}", "isb", in(reg) (self.tcr & !(1 << 7)), options(nostack));
        }
        invalidate_all();
        self.active = true;
    }
}

fn read_ttbr0() -> u64 {
    let value;
    unsafe {
        asm!("mrs {}, ttbr0_el1", out(reg) value, options(nomem, nostack));
    }
    value
}
fn current_root() -> usize {
    (read_ttbr0() & DESC_ADDR) as usize
}
unsafe fn select_root(ttbr: u64) {
    asm!("dsb sy", "msr ttbr0_el1, {}", "isb", in(reg) ttbr, options(nostack));
    invalidate_all();
}
struct RestoreRoot(u64);
impl Drop for RestoreRoot {
    fn drop(&mut self) {
        unsafe { select_root(self.0) };
    }
}

unsafe fn invalidate_va(va: usize) {
    asm!("dsb sy", "tlbi vaae1is, {}", "dsb sy", "isb",
        in(reg) va >> 12, options(nostack));
}

unsafe fn invalidate_all() {
    asm!(
        "dsb sy",
        "tlbi vmalle1is",
        "dsb sy",
        "isb",
        options(nostack)
    );
}

#[derive(Clone, Copy)]
pub(super) enum Probe {
    El1Read,
    El1Write,
    El0Read,
    El0Write,
}

pub(super) fn translate(va: usize, probe: Probe) -> Option<usize> {
    let par: u64;
    unsafe {
        // PAR_EL1 belongs to this CPU. Boot does not permit IRQ handlers to
        // perform competing probes.
        match probe {
            Probe::El1Read => asm!("at s1e1r, {va}", "isb", "mrs {pa}, par_el1",
                va=in(reg) va, pa=out(reg) par, options(nostack)),
            Probe::El1Write => asm!("at s1e1w, {va}", "isb", "mrs {pa}, par_el1",
                va=in(reg) va, pa=out(reg) par, options(nostack)),
            Probe::El0Read => asm!("at s1e0r, {va}", "isb", "mrs {pa}, par_el1",
                va=in(reg) va, pa=out(reg) par, options(nostack)),
            Probe::El0Write => asm!("at s1e0w, {va}", "isb", "mrs {pa}, par_el1",
                va=in(reg) va, pa=out(reg) par, options(nostack)),
        }
    }
    (par & 1 == 0).then_some((par & DESC_ADDR) as usize | (va & (PAGE_SIZE - 1)))
}

/// Validate the complete virtual span against the expected physical backing,
/// including any partial endpoint pages, using the CPU's actual translations.
pub(super) fn translated(va: usize, pa: usize, size: usize, probe: Probe) -> bool {
    if size == 0 || (va ^ pa) & (PAGE_SIZE - 1) != 0 {
        return false;
    }
    let Some(end) = pa.checked_add(size) else {
        return false;
    };
    let mut phys = pa & !(PAGE_SIZE - 1);
    let mut virt = va & !(PAGE_SIZE - 1);
    while phys < end {
        if translate(virt, probe) != Some(phys) {
            return false;
        }
        let Some(next) = phys.checked_add(PAGE_SIZE) else {
            return false;
        };
        phys = next;
        let Some(next) = virt.checked_add(PAGE_SIZE) else {
            return false;
        };
        virt = next;
    }
    true
}
