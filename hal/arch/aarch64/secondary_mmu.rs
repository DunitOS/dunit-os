//! AP-owned identity and high-half translation roots, never shared with
//! the BSP or a user root. Source-only private hardware qualification.
use super::super::mmu::{translated, Mmu, Probe, SecondaryAccess};
use super::{cache_transfer, Context, SecondaryGic};
use crate::{boot_frames::PAGE_SIZE, pmm_pool::PhysicalMemoryManager};
use core::arch::asm;

pub(super) const CODE_HIGH: usize = 0xffff_8000_0000_0000;
pub(super) const CONTEXT_HIGH: usize = 0xffff_8000_0001_0000;
pub(super) const STACK_HIGH: usize = 0xffff_8000_0002_0000;
pub(super) const STACK_TOP_HIGH: usize = STACK_HIGH + PAGE_SIZE;
pub(super) const GUARD_HIGH: usize = STACK_HIGH - PAGE_SIZE;
pub(super) const HANDSHAKE_HIGH: usize = 0xffff_8000_0003_0000;
const MASK: usize = (1usize << 48) - 1;
const MAX_MAPS: usize = 9;
#[derive(Clone, Copy)]
struct Mapping {
    va: usize,
    phys: usize,
    access: SecondaryAccess,
}
struct Root<'p> {
    tree: Mmu<'p>,
    maps: [Option<Mapping>; MAX_MAPS],
    count: usize,
    remote: bool,
}
impl<'p> Root<'p> {
    fn new(pool: &'p PhysicalMemoryManager, hhdm: usize) -> Option<Self> {
        Some(Self {
            tree: unsafe { Mmu::new(pool, hhdm)? },
            maps: [None; MAX_MAPS],
            count: 0,
            remote: false,
        })
    }
    fn map(&mut self, key: usize, phys: usize, access: SecondaryAccess) -> Option<()> {
        if self.remote || self.count == MAX_MAPS {
            return None;
        }
        unsafe {
            self.tree.map_secondary_borrowed(key, phys, access)?;
        }
        self.maps[self.count] = Some(Mapping {
            va: key,
            phys,
            access,
        });
        self.count += 1;
        Some(())
    }
    fn clean(&self) -> Option<()> {
        self.tree
            .clean_secondary_tables(|va, n| unsafe { cache_transfer(va, n, true) })
    }
}
impl Drop for Root<'_> {
    fn drop(&mut self) {
        if self.remote {
            return;
        } // fail closed: retain all root/table frames
        for mapping in self.maps.iter().flatten() {
            unsafe {
                self.tree
                    .unmap_secondary_borrowed(mapping.va, mapping.phys, mapping.access)
                    .expect("owned private AP map retirement");
            }
        }
        unsafe {
            self.tree
                .release_empty_secondary_root()
                .expect("empty private AP root");
        }
    }
}

pub(super) struct ApRoots<'p> {
    low: Root<'p>,
    high: Root<'p>,
    tcr: u64,
    mair: u64,
}
impl<'p> ApRoots<'p> {
    pub(super) fn prepare(
        pool: &'p PhysicalMemoryManager,
        hhdm: usize,
        entry: usize,
        entry_len: usize,
        arena: usize,
        gic: SecondaryGic,
        local: usize,
    ) -> Option<Self> {
        let mut low = Root::new(pool, hhdm)?;
        let mut high = Root::new(pool, hhdm)?;
        let pages = entry_len.div_ceil(PAGE_SIZE);
        if !(1..=2).contains(&pages) || entry % PAGE_SIZE != 0 || arena % PAGE_SIZE != 0 {
            return None;
        }
        for i in 0..pages {
            let phys = entry.checked_add(i * PAGE_SIZE)?;
            low.map(phys, phys, SecondaryAccess::ReadExecute)?;
            high.map(
                (CODE_HIGH + i * PAGE_SIZE) & MASK,
                phys,
                SecondaryAccess::ReadExecute,
            )?;
        }
        for (i, alias) in [CONTEXT_HIGH, STACK_HIGH, HANDSHAKE_HIGH]
            .into_iter()
            .enumerate()
        {
            let phys = arena.checked_add(i * PAGE_SIZE)?;
            low.map(phys, phys, SecondaryAccess::ReadWrite)?;
            high.map(alias & MASK, phys, SecondaryAccess::ReadWrite)?;
        }
        low.map(gic.dist, gic.dist, SecondaryAccess::Device)?;
        low.map(local, local, SecondaryAccess::Device)?;
        if gic.kind == 3 {
            let sgi = local.checked_add(0x10000)?;
            low.map(sgi, sgi, SecondaryAccess::Device)?;
        }
        let (mut tcr, mair): (u64, u64);
        unsafe {
            asm!("mrs {}, TCR_EL1","mrs {}, MAIR_EL1",out(reg)tcr,out(reg)mair,options(nomem,nostack));
        }
        // Same proven BSP 48-bit/4K TTBR0 walk and MAIR, with private TTBR1
        // geometry set to the matching 48-bit/4K regime. Keep physical IPS
        // and walk cache/shareability, explicitly enable both walks and
        // disable top-byte-ignore. Never install shared BSP TTBR1 here.
        if tcr & 0x3f != 16 || (tcr >> 14) & 3 != 0 || (tcr >> 59) & 1 != 0 {
            return None;
        }
        let irgn = (tcr >> 8) & 3;
        let orgn = (tcr >> 10) & 3;
        let sh = (tcr >> 12) & 3;
        let mask =
            (0x3f << 16) | (1 << 22) | (1 << 23) | (0xff << 24) | (1 << 7) | (1 << 37) | (1 << 38);
        tcr = (tcr & !mask) | (16 << 16) | (irgn << 24) | (orgn << 26) | (sh << 28) | (2 << 30);
        low.clean()?;
        high.clean()?;
        Some(Self {
            low,
            high,
            tcr,
            mair,
        })
    }
    pub(super) fn populate(&self, c: &mut Context, entry: usize, arena: usize, sender: u64) {
        c.ap_low = self.low.tree.root() as u64;
        c.ap_high = self.high.tree.root() as u64;
        c.ap_tcr = self.tcr;
        c.ap_mair = self.mair;
        c.code_phys = entry as u64;
        c.code_high = CODE_HIGH as u64;
        c.arena_phys = arena as u64;
        c.ctx_high = CONTEXT_HIGH as u64;
        c.stack_high_top = STACK_TOP_HIGH as u64;
        c.guard_high = GUARD_HIGH as u64;
        c.handshake_high = HANDSHAKE_HIGH as u64;
        c.ipi_sender = sender;
    }
    /// After submission the roots and all table frames remain retained,
    /// even on error paths, until the strict power transition is proven OFF.
    #[cfg(feature = "arm-secondary-fanout-probe")]
    pub(super) fn roots(&self) -> (usize, usize) {
        (self.low.tree.root(), self.high.tree.root())
    }
    pub(super) fn submitted(&mut self) {
        self.low.remote = true;
        self.high.remote = true;
    }
    pub(super) fn powered_off(&mut self) {
        self.low.remote = false;
        self.high.remote = false;
    }
}

/// Real bounded PMM exhaustion during unpublished root construction. Eight
/// frames allow both roots and their first code paths, then the remaining
/// identity data/MMIO branch allocation must fail. All borrowed code and the
/// three context/stack/handshake pages stay outside that child allocator.
pub(super) fn prove_oom(
    pool: &PhysicalMemoryManager,
    hhdm: usize,
    entry: usize,
    entry_len: usize,
    gic: SecondaryGic,
    local: usize,
) -> Option<()> {
    const CHILD: usize = 8;
    const TOTAL: usize = 1 + CHILD + 3;
    let before = pool.available_memory();
    let arena = pool.alloc_contiguous(TOTAL)?;
    let phys = arena.as_usize();
    let tested = (|| {
        let va = hhdm.checked_add(phys)?;
        if !translated(va, phys, TOTAL * PAGE_SIZE, Probe::El1Write) {
            return None;
        }
        let bitmap = unsafe { core::slice::from_raw_parts_mut(va as *mut u8, 1) };
        let child =
            PhysicalMemoryManager::new(phys.checked_add(PAGE_SIZE)?, CHILD * PAGE_SIZE, bitmap);
        let data = phys.checked_add((1 + CHILD) * PAGE_SIZE)?;
        if ApRoots::prepare(&child, hhdm, entry, entry_len, data, gic, local).is_some() {
            return None;
        }
        (child.available_memory() == CHILD * PAGE_SIZE).then_some(())
    })();
    pool.free_contiguous(arena, TOTAL);
    tested?;
    (pool.available_memory() == before).then_some(())
}
