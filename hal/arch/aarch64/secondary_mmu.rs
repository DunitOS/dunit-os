//! AP-owned identity and high-half translation roots, never shared with
//! the BSP or a user root. Source-only private hardware qualification.
use super::super::mmu::{translated, Mmu, Probe, SecondaryAccess};
#[cfg(feature = "arm-secondary-atomic-probe")]
use super::MAX_CPUS;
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
const MAX_MAPS: usize = if cfg!(feature = "arm-secondary-el0-alt-probe") {
    23
} else if cfg!(feature = "arm-secondary-el0-timer-probe") {
    20
} else if cfg!(feature = "arm-secondary-el0-probe") {
    18
} else if cfg!(feature = "arm-secondary-child-pmm-probe") {
    16
} else {
    9
};
/// A deliberately shared, separately owned coherent fixture page, never
/// a PMM allocator or general scheduling data structure.
#[derive(Clone, Copy)]
#[allow(dead_code)]
pub(super) struct SharedSpec {
    pub(super) phys: usize,
    pub(super) index: usize,
    pub(super) count: usize,
    pub(super) child_control: usize,
    pub(super) child_data: usize,
}
#[cfg(feature = "arm-secondary-atomic-probe")]
pub(super) const ATOMIC_HIGH: usize = 0xffff_8000_0007_0000;

#[cfg(feature = "arm-secondary-tlbi-probe")]
pub(super) const PROBE_HIGH: usize = 0xffff_8000_0004_0000;
#[cfg(feature = "arm-secondary-tlbi-probe")]
const CONTROL_HIGH: usize = 0xffff_8000_0005_0000;

#[cfg(feature = "arm-secondary-tlbi-probe")]
struct ProbeFrames<'p> {
    pool: &'p PhysicalMemoryManager,
    arena: crate::pmm_pool::PhysicalAddress,
    table_va: usize,
    slot_offset: usize,
    old_desc: u64,
    new_desc: u64,
    old_value: u64,
    new_value: u64,
    remote: bool,
    returned_state: u64,
}
#[cfg(feature = "arm-secondary-tlbi-probe")]
impl Drop for ProbeFrames<'_> {
    fn drop(&mut self) {
        if !self.remote {
            self.pool.free_contiguous(self.arena, 2);
        }
    }
}
#[cfg(feature = "arm-secondary-tlbi-probe")]
impl<'p> ProbeFrames<'p> {
    fn prepare(
        pool: &'p PhysicalMemoryManager,
        hhdm: usize,
        high: &mut Root<'p>,
        target: u64,
    ) -> Option<Self> {
        let arena = pool.alloc_contiguous_below(2, 1usize << 48)?;
        let phys = arena.as_usize();
        let mut probe = Self {
            pool,
            arena,
            table_va: 0,
            slot_offset: 0,
            old_desc: 0,
            new_desc: 0,
            old_value: 0xa0761d6478bd642fu64 ^ target,
            new_value: 0xe7037ed1a0b428dbu64 ^ target,
            remote: false,
            returned_state: 0,
        };
        let newer = phys.checked_add(PAGE_SIZE)?;
        let va = hhdm.checked_add(phys)?;
        if !translated(va, phys, 2 * PAGE_SIZE, Probe::El1Write) {
            return None;
        }
        unsafe {
            core::ptr::write_bytes(va as *mut u8, 0, 2 * PAGE_SIZE);
            core::ptr::write_volatile(va as *mut u64, probe.old_value);
            core::ptr::write_volatile((va + PAGE_SIZE) as *mut u64, probe.new_value);
            cache_transfer(va, 2 * PAGE_SIZE, true)?;
        }
        high.map(PROBE_HIGH & MASK, phys, SecondaryAccess::ReadOnly)?;
        let (table, offset, old_desc, new_desc) =
            high.tree
                .secondary_probe_leaf(PROBE_HIGH & MASK, phys, newer)?;
        // One private, precisely validated L3 table frame, mapped RW/NX
        // with table-walk-matching cacheability/shareability. Only the AP
        // itself changes its single dedicated RO probe leaf while online.
        high.map(CONTROL_HIGH & MASK, table, SecondaryAccess::TableControl)?;
        probe.table_va = hhdm.checked_add(table)?;
        probe.slot_offset = offset;
        probe.old_desc = old_desc;
        probe.new_desc = new_desc;
        Some(probe)
    }
    fn populate(&self, c: &mut Context) {
        c.probe_va = PROBE_HIGH as u64;
        c.probe_old_pa = self.arena.as_usize() as u64;
        c.probe_new_pa = c.probe_old_pa + PAGE_SIZE as u64;
        c.probe_old_desc = self.old_desc;
        c.probe_new_desc = self.new_desc;
        c.probe_slot = (CONTROL_HIGH + self.slot_offset) as u64;
        c.probe_old_value = self.old_value;
        c.probe_new_value = self.new_value;
    }
    fn discard_initial_table_alias(&self) -> Option<()> {
        // Already cleaned by the root walk; discard bootstrap HHDM alias
        // before any remote AP accesses its own control alias.
        unsafe { cache_transfer(self.table_va, PAGE_SIZE, false) }
    }
    fn restore_for_retirement(&mut self) -> Option<()> {
        // Caller proved authoritative OFF; no AP can access either frame.
        // Restore the exact recorded old mapping only for normal owner
        // retirement. Invalid/old/new are the only admitted states.
        unsafe {
            cache_transfer(self.table_va, PAGE_SIZE, false)?;
            let slot = (self.table_va + self.slot_offset) as *mut u64;
            let value = core::ptr::read_volatile(slot);
            self.returned_state = if value == self.old_desc {
                1
            } else if value == 0 {
                2
            } else if value == self.new_desc {
                3
            } else {
                return None;
            };
            core::ptr::write_volatile(slot, self.old_desc);
        }
        Some(())
    }
}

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
    #[cfg(feature = "arm-secondary-rust-service-probe")]
    compute: super::secondary_compute::ComputeImage,
    #[cfg(feature = "arm-secondary-atomic-probe")]
    shared: Option<SharedSpec>,
    #[cfg(feature = "arm-secondary-tlbi-probe")]
    probe: Option<ProbeFrames<'p>>,
    #[cfg(feature = "arm-secondary-el0-probe")]
    user: Option<super::secondary_el0::ApUserRoot<'p>>,
    #[cfg(feature = "arm-secondary-el0-alt-probe")]
    alt_user: Option<super::secondary_el0::ApUserRoot<'p>>,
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
        #[allow(unused_variables)] probe_target: Option<u64>,
        #[allow(unused_variables)] shared: Option<SharedSpec>,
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
        #[cfg(feature = "arm-secondary-tlbi-probe")]
        let probe = if let Some(target) = probe_target {
            Some(ProbeFrames::prepare(pool, hhdm, &mut high, target)?)
        } else {
            None
        };
        #[cfg(feature = "arm-secondary-rust-service-probe")]
        let compute = {
            let image = super::secondary_compute::image()?;
            high.map(
                super::secondary_compute::COMPUTE_HIGH & MASK,
                image.phys,
                SecondaryAccess::ReadExecute,
            )?;
            image
        };
        #[cfg(feature = "arm-secondary-atomic-probe")]
        if let Some(spec) = shared {
            if spec.count < 2 || spec.count > MAX_CPUS - 1 || spec.index >= spec.count {
                return None;
            }
            high.map(ATOMIC_HIGH & MASK, spec.phys, SecondaryAccess::ReadWrite)?;
            #[cfg(feature = "arm-secondary-child-pmm-probe")]
            if spec.child_control != 0 {
                if spec.child_data == 0 {
                    return None;
                }
                low.map(
                    super::secondary_child_pmm::CONTROL_LOW,
                    spec.child_control,
                    SecondaryAccess::ReadWrite,
                )?;
                for i in 0..spec.count {
                    high.map(
                        (super::secondary_child_pmm::DATA_HIGH + i * PAGE_SIZE) & MASK,
                        spec.child_data.checked_add(i * PAGE_SIZE)?,
                        SecondaryAccess::ReadWrite,
                    )?;
                }
            }
        }
        #[cfg(feature = "arm-secondary-el0-probe")]
        let user = if shared.is_some_and(|spec|spec.child_control!=0) {
            let user=super::secondary_el0::ApUserRoot::prepare(pool,hhdm)?;
            high.map(super::secondary_el0::STUB_HIGH & MASK,user.stub_phys(),SecondaryAccess::ReadExecute)?;
            high.map(super::secondary_el0::STACK_ALIAS & MASK,user.stack_phys(),SecondaryAccess::ReadWrite)?;
            #[cfg(feature = "arm-secondary-el0-timer-probe")]
            {
                high.map(super::secondary_el0_timer::STUB_HIGH & MASK,user.timer_stub_phys(),SecondaryAccess::ReadExecute)?;
                if gic.kind==2 {
                    high.map(super::secondary_el0_timer::GIC_HIGH & MASK,local,SecondaryAccess::Device)?;
                }
            }
            Some(user)
        } else {None};
        #[cfg(feature = "arm-secondary-el0-alt-probe")]
        let alt_user=if let Some(a)=&user {
            let b=super::secondary_el0::ApUserRoot::prepare(pool,hhdm)?;
            for i in 0..2 {
                high.map((super::secondary_el0_alt::STUB_HIGH+i*PAGE_SIZE)&MASK,a.alt_stub_phys().checked_add(i*PAGE_SIZE)?,SecondaryAccess::ReadExecute)?;
            }
            high.map(super::secondary_el0_alt::B_STACK_ALIAS&MASK,b.stack_phys(),SecondaryAccess::ReadWrite)?;
            Some(b)
        }else{None};
        low.clean()?;
        high.clean()?;
        #[cfg(feature = "arm-secondary-tlbi-probe")]
        if let Some(p) = &probe {
            p.discard_initial_table_alias()?;
        }
        Some(Self {
            low,
            high,
            tcr,
            mair,
            #[cfg(feature = "arm-secondary-rust-service-probe")]
            compute,
            #[cfg(feature = "arm-secondary-atomic-probe")]
            shared,
            #[cfg(feature = "arm-secondary-tlbi-probe")]
            probe,
            #[cfg(feature = "arm-secondary-el0-probe")]
            user,
            #[cfg(feature = "arm-secondary-el0-alt-probe")]
            alt_user,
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
        #[cfg(feature = "arm-secondary-rust-service-probe")]
        {
            c.rust_compute_entry =
                (super::secondary_compute::COMPUTE_HIGH + self.compute.entry_offset) as u64;
            c.rust_compute_phys = self.compute.phys as u64;
        }
        #[cfg(feature = "arm-secondary-atomic-probe")]
        if let Some(spec) = self.shared {
            c.atomic_entry =
                (super::secondary_compute::COMPUTE_HIGH + self.compute.atomic_offset) as u64;
            c.atomic_shared_va = ATOMIC_HIGH as u64;
            c.atomic_shared_phys = spec.phys as u64;
            c.atomic_index = spec.index as u64;
            c.atomic_count = spec.count as u64;
            #[cfg(feature = "arm-secondary-child-pmm-probe")]
            if spec.child_control != 0 {
                c.child_pmm_entry =
                    (super::secondary_compute::COMPUTE_HIGH + self.compute.child_offset) as u64;
                c.child_control_va = super::secondary_child_pmm::CONTROL_LOW as u64;
                c.child_control_phys = spec.child_control as u64;
                c.child_data_va = super::secondary_child_pmm::DATA_HIGH as u64;
                c.child_data_phys = spec.child_data as u64;
            }
        }
        #[cfg(feature = "arm-secondary-tlbi-probe")]
        if let Some(probe) = &self.probe {
            probe.populate(c);
        }
        #[cfg(feature = "arm-secondary-el0-probe")]
        if let Some(user)=&self.user {user.populate(c);}
        #[cfg(feature = "arm-secondary-el0-alt-probe")]
        if let (Some(a),Some(b))=(&self.user,&self.alt_user) {a.populate_alt(&mut c.el0_alt,false);b.populate_alt(&mut c.el0_alt,true);}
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
        #[cfg(feature = "arm-secondary-el0-probe")]
        if let Some(user)=&mut self.user {user.submitted();}
        #[cfg(feature = "arm-secondary-el0-alt-probe")]
        if let Some(user)=&mut self.alt_user {user.submitted();}
        #[cfg(feature = "arm-secondary-tlbi-probe")]
        if let Some(probe) = &mut self.probe {
            probe.remote = true;
        }
    }
    #[cfg(feature = "arm-secondary-tlbi-probe")]
    pub(super) fn probe_retired_state(&self) -> u64 {
        self.probe.as_ref().map_or(0, |p| p.returned_state)
    }
    #[cfg(feature = "arm-secondary-el0-probe")]
    pub(super) fn user_identity(&self)->Option<(usize,usize,usize)> {self.user.as_ref().map(|u|u.identity())}
    #[cfg(feature = "arm-secondary-el0-probe")]
    pub(super) fn user_retired_stack(&self)->(u64,u64) {self.user.as_ref().map_or((0,0),|u|u.retired_stack())}
    #[cfg(feature = "arm-secondary-el0-timer-probe")]
    pub(super) fn user_retired_timer_flag(&self)->u64 {self.user.as_ref().map_or(0,|u|u.retired_timer_flag())}
    #[cfg(feature = "arm-secondary-el0-alt-probe")]
    pub(super) fn alt_identity(&self)->Option<(usize,usize,usize)> {self.alt_user.as_ref().map(|u|u.identity())}
    #[cfg(feature = "arm-secondary-el0-alt-probe")]
    pub(super) fn alt_retired(&self)->((u64,u64,u64,u64),(u64,u64,u64,u64)) {
        (self.user.as_ref().map_or((0,0,0,0),|u|u.retired_alt()),self.alt_user.as_ref().map_or((0,0,0,0),|u|u.retired_alt()))
    }
    pub(super) fn powered_off(&mut self) -> Option<()> {
        // If a returned probe leaf is not one of its exact expected
        // states, retain its physical data and root ownership.
        #[cfg(feature = "arm-secondary-tlbi-probe")]
        if let Some(probe) = &mut self.probe {
            probe.restore_for_retirement()?;
            probe.remote = false;
        }
        #[cfg(feature = "arm-secondary-el0-probe")]
        if let Some(user)=&mut self.user {user.powered_off()?;}
        #[cfg(feature = "arm-secondary-el0-alt-probe")]
        if let Some(user)=&mut self.alt_user {user.powered_off()?;}
        self.low.remote = false;
        self.high.remote = false;
        Some(())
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
        if ApRoots::prepare(&child, hhdm, entry, entry_len, data, gic, local, None, None).is_some()
        {
            return None;
        }
        (child.available_memory() == CHILD * PAGE_SIZE).then_some(())
    })();
    pool.free_contiguous(arena, TOTAL);
    tested?;
    (pool.available_memory() == before).then_some(())
}
