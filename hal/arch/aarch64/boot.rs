//! AArch64 EL1 early bring-up. No firmware services, scheduler or EL0 tasks
//! after this handoff. Limine owns the initial stack and high-half mappings.
use crate::{
    arch::local_irq,
    boot_frames::{self, MemRegion, PAGE_SIZE},
    pmm_pool::PhysicalMemoryManager,
};
use core::{arch::asm, fmt::Write, panic::PanicInfo};
use limine::{firmware_type::FirmwareType, memory_map::EntryType, request::*, BaseRevision};
#[path = "archive_handoff.rs"]
mod archive_handoff;
#[path = "early_uart.rs"]
mod early_uart;
#[cfg(feature="arm-el0-probe")]
#[path="el0_smoke.rs"]
mod el0_smoke;
#[cfg(feature="arm-el0-probe")]
#[path="switch_smoke.rs"]
mod switch_smoke;
#[cfg(feature="arm-el0-probe")]
#[path="minimal_app_smoke.rs"]
mod minimal_app_smoke;
#[path = "early_irq.rs"]
mod early_irq;
#[path = "smp_dt.rs"]
mod smp_dt;
#[cfg(feature = "arm-secondary-probe")]
#[path = "secondary.rs"]
mod secondary;
#[path = "memfs_smoke.rs"]
mod memfs_smoke;
#[path = "vfs_smoke.rs"]
mod vfs_smoke;
#[path = "heap_runtime.rs"]
pub(crate) mod heap_runtime;
#[path = "heap_smoke.rs"]
mod heap_smoke;
#[path = "mmu.rs"]
mod mmu;
#[path = "pci_dt.rs"]
mod pci_dt;
#[path = "early_pci.rs"]
mod early_pci;
#[path = "virtio_ring_smoke.rs"]
mod virtio_ring_smoke;
#[path = "mmu_smoke.rs"]
mod mmu_smoke;
#[path = "user_space.rs"]
mod user_space;
#[path = "user_space_smoke.rs"]
mod user_space_smoke;
#[path = "user_pins_smoke.rs"]
mod user_pins_smoke;
#[path = "lazy_fault.rs"]
mod lazy_fault;
#[path = "user_lazy_smoke.rs"]
mod user_lazy_smoke;
#[path = "user_lazy_range_smoke.rs"]
mod user_lazy_range_smoke;
#[cfg(feature = "arm-el0-probe")]
#[path = "user_vm_fault_smoke.rs"]
mod user_vm_fault_smoke;
use mmu::{translated, Mmu, Probe};

#[used]
#[link_section = ".limine_requests_start_marker"]
static START: RequestsStartMarker = RequestsStartMarker::new();
#[used]
#[link_section = ".limine_requests"]
static REV: BaseRevision = BaseRevision::with_revision(3);
#[used]
#[link_section = ".limine_requests"]
static MAP: MemoryMapRequest = MemoryMapRequest::new();
#[used]
#[link_section = ".limine_requests"]
static HHDM: HhdmRequest = HhdmRequest::new();
#[used]
#[link_section = ".limine_requests"]
static DTB: DeviceTreeBlobRequest = DeviceTreeBlobRequest::new();
#[used]
#[link_section = ".limine_requests"]
static FW: FirmwareTypeRequest = FirmwareTypeRequest::new();
#[used]
#[link_section = ".limine_requests_end_marker"]
static END: RequestsEndMarker = RequestsEndMarker::new();

fn park() -> ! {
    unsafe { local_irq::park_forever() }
}
#[panic_handler]
fn panic(_: &PanicInfo<'_>) -> ! {
    park()
}

#[no_mangle]
pub extern "C" fn _start() -> ! {
    bring_up();
    park()
}

fn bring_up() -> Option<()> {
    if !REV.is_supported() || FW.get_response()?.firmware_type() != FirmwareType::UEFI_64 {
        return None;
    }
    let el: u64;
    let daif: u64;
    unsafe {
        asm!("mrs {}, CurrentEL", out(reg) el, options(nomem, nostack));
        asm!("mrs {}, DAIF", out(reg) daif, options(nomem, nostack));
    }
    // Must hold before touching translation registers. No IRQ unmask is legal
    // before installing exception vectors and initializing an interrupt controller.
    if el >> 2 != 1 || local_irq::enabled() {
        return None;
    }
    let entries = MAP.get_response()?.entries();
    let regions = entries.iter().map(|e| MemRegion {
        base: e.base,
        length: e.length,
        region_type: u32::from(e.entry_type != EntryType::USABLE),
        _pad: 0,
    });
    let bounds = boot_frames::pool_bounds(regions.clone())?;
    let hhdm = usize::try_from(HHDM.get_response()?.offset()).ok()?;
    // Only usable firmware RAM may enter the frame manager. Reject malformed
    // ranges that overlap RAM ownership or wrap (never silently trust a hole).
    for (index, e) in entries.iter().enumerate() {
        let end = e.base.checked_add(e.length)?;
        if e.entry_type != EntryType::USABLE {
            continue;
        }
        if entries.iter().enumerate().any(|(other, r)| {
            index != other
                && r.length != 0
                && e.length != 0
                && e.base < r.base.saturating_add(r.length)
                && r.base < end
        }) {
            return None;
        }
    }
    let boot_mpidr: u64;
    unsafe { asm!("mrs {}, MPIDR_EL1", out(reg) boot_mpidr, options(nomem,nostack)); }
    let (uart_phys, irq_config, pci_config, topology, dtb_lo, dtb_hi) = {
        let p = DTB.get_response()?.dtb_ptr() as usize;
        let phys = p.checked_sub(hhdm)? as u64;
        let region = entries.iter().find(|e| {
            e.entry_type != EntryType::BAD_MEMORY
                && e.entry_type != EntryType::FRAMEBUFFER
                && phys >= e.base
                && e.base.checked_add(e.length).is_some_and(|end| phys < end)
        })?;
        let remain =
            usize::try_from(region.base.checked_add(region.length)?.checked_sub(phys)?).ok()?;
        if remain < 40 || !translated(p, phys as usize, 40, Probe::El1Read) {
            return None;
        }
        let header = unsafe { core::slice::from_raw_parts(p as *const u8, 40) };
        let size = u32::from_be_bytes(header[4..8].try_into().ok()?) as usize;
        if !(40..=remain.min(16 * 1024 * 1024)).contains(&size)
            || !translated(p, phys as usize, size, Probe::El1Read)
        {
            return None;
        }
        let bytes = unsafe { core::slice::from_raw_parts(p as *const u8, size) };
        // AAVMF/Limine v8 may describe the still-live firmware DTB as
        // USABLE. Carve its entire page span out before allocator creation.
        let pci = pci_dt::discover(bytes);
        if pci == Err(pci_dt::Error::InvalidFdt) {
            return None;
        }
        (
            early_uart::discover(bytes)?,
            early_irq::discover(bytes)?,
            pci,
            smp_dt::discover(bytes,boot_mpidr),
            phys & !(PAGE_SIZE as u64 - 1),
            phys.checked_add(size as u64)?
                .checked_next_multiple_of(PAGE_SIZE as u64)?,
        )
    };
    let uart_end = uart_phys.checked_add(PAGE_SIZE)? as u64;
    if entries.iter().any(|e| {
        (e.entry_type == EntryType::USABLE
            || e.entry_type == EntryType::BOOTLOADER_RECLAIMABLE
            || e.entry_type == EntryType::EXECUTABLE_AND_MODULES)
            && e.base < uart_end
            && e.base.saturating_add(e.length) > uart_phys as u64
    }) {
        return None;
    }
    // Every exact GIC page must describe device memory, must not alias
    // the console or the live DTB, and must not overlap any non-reserved
    // Limine memory allocation. DT-discovered MMIO may be outside the map.
    for (_, phys) in irq_config.pages() {
        let start = phys as u64;
        let end = start.checked_add(PAGE_SIZE as u64)?;
        if phys == uart_phys || (start < dtb_hi && dtb_lo < end)
            || entries.iter().any(|e| e.entry_type != EntryType::RESERVED
                && e.base < end && e.base.saturating_add(e.length) > start)
        {
            return None;
        }
    }
    let alloc_regions = regions.flat_map(|r| {
        let end = r.base + r.length; // validated above
        let after = r.base.max(dtb_hi);
        [
            MemRegion {
                length: end.min(dtb_lo).saturating_sub(r.base),
                ..r
            },
            MemRegion {
                base: after,
                length: end.saturating_sub(after),
                ..r
            },
        ]
    });
    // Back the production bitmap with reserved usable frames, not a second
    // ARM-only allocator or a fixed 5-frame scratch reservation.
    let pool_size = bounds.1.checked_sub(bounds.0)?;
    let bitmap_bytes = (pool_size / PAGE_SIZE).div_ceil(8);
    let bitmap_pages = bitmap_bytes.div_ceil(PAGE_SIZE);
    let (bitmap_phys, _) = boot_frames::first_fit(alloc_regions.clone(), bounds, bitmap_pages)?;
    let bitmap_va = hhdm.checked_add(bitmap_phys)?;
    if !translated(
        bitmap_va,
        bitmap_phys,
        bitmap_pages.checked_mul(PAGE_SIZE)?,
        Probe::El1Write,
    ) {
        return None;
    }
    let bitmap = unsafe { core::slice::from_raw_parts_mut(bitmap_va as *mut u8, bitmap_bytes) };
    let pool = PhysicalMemoryManager::new(bounds.0, pool_size, bitmap);
    pool.reserve_all_frames();
    for region in alloc_regions.filter(|r| r.region_type == boot_frames::MEMMAP_USABLE) {
        pool.mark_region_free_in_pool(region.base, region.length);
    }
    pool.mark_range_used_in_pool(bitmap_phys, bitmap_pages);
    if bounds.0 == 0 {
        pool.mark_range_used_in_pool(0, 1);
    }
    // Publish the exact pool used by the MMU, once. Its bitmap is reserved.
    let pool = heap_runtime::publish(pool, hhdm)?;
    let mut mmu = unsafe { Mmu::new(pool, hhdm)? };
    unsafe {
        mmu.map_device(early_uart::VA, uart_phys)?;
        for (va, phys) in irq_config.pages() { mmu.map_device(va, phys)?; }
        mmu.activate();
    }
    if mmu::translate(early_uart::VA, Probe::El1Write) != Some(uart_phys)
        || mmu::translate(early_uart::VA, Probe::El0Read).is_some()
    {
        return None;
    }
    for (va, phys) in irq_config.pages() {
        if mmu::translate(va, Probe::El1Write) != Some(phys)
            || mmu::translate(va, Probe::El0Read).is_some() {
            return None;
        }
    }
    let mut uart = unsafe { early_uart::mapped() };
    crate::clock::arm::init()?;
    let freq=crate::arch::timer::frequency();
    let count=crate::arch::timer::counter();
    writeln!(
        uart,
        "[Green Tea] AArch64 Limine UEFI: EL={} DAIF={:#x} timer={}Hz count={}",
        el >> 2,
        daif,
        freq,
        count
    )
    .ok()?;
    if freq == 0 {
        return None;
    }
    match topology {
        Ok(cpus) => writeln!(uart,"[Green Tea] ARM CPU topology: enabled={} boot={:#x} affinities={:#x?} PSCI={:?}; BSP-only runtime",cpus.count(),cpus.boot,cpus.ids(),cpus.conduit).ok()?,
        Err(error) => writeln!(uart,"[Green Tea] ARM CPU topology not admitted: {:?}; BSP-only runtime",error).ok()?,
    }
    mmu_smoke::run(&mut mmu, pool, hhdm, entries.len(), bounds, &mut uart)?;
    heap_runtime::initialize()?;
    heap_smoke::run(pool, &mut uart)?;
    let root_archive = match archive_handoff::root_module(entries, hhdm,
        |va, pa, n| translated(va, pa, n, Probe::El1Read)) {
        Ok(module) => module,
        Err(error) => {
            writeln!(uart, "[Green Tea] ARM archive rejected: {:?}", error).ok()?;
            return None;
        }
    };
    if let Some(module) = root_archive {
        // The exact same immutable store used by x86 VFS, after the common
        // heap (its names/table require allocation) has been initialized.
        crate::initrd::set_module(module.as_ptr(), module.len());
        let count = match crate::initrd::init() {
            Ok(count) => count,
            Err(error) => {
                // The real store caches the failed whole parse; never expose
                // a prefix of a malformed archive to a later consumer.
                if crate::initrd::get_initrd().is_some() || crate::initrd::file_count() != 0
                    || crate::initrd::init() != Err(error) {
                    return None;
                }
                writeln!(uart, "[Green Tea] ARM archive rejected: {}", error.message()).ok()?;
                writeln!(uart, "[ARM-INITRD] malformed archive; no store published").ok()?;
                return None;
            }
        };
        let store = crate::initrd::get_initrd()?;
        if crate::initrd::init().ok()? != count || crate::initrd::file_count() != count
            || !core::ptr::eq(store, crate::initrd::get_initrd()?) {
            return None;
        }
        let start = module.as_ptr() as usize;
        let end = start.checked_add(module.len())?;
        let mut inspected_elfs = 0;
        let mut payload_bytes = 0usize;
        for entry in store.entries() {
            let ptr = entry.data.as_ptr() as usize;
            // File payloads are references into the validated module while
            // names and the file table live in the shared heap. No copy.
            if ptr < start || ptr.checked_add(entry.data.len())? > end {
                return None;
            }
            payload_bytes = payload_bytes.checked_add(entry.data.len())?;
            if entry.data.starts_with(&crate::elf_decoder::ELF_MAGIC) {
                user_space_smoke::verify_elf(entry.data, pool, &mmu, hhdm)?;
                inspected_elfs += 1;
            }
        }
        writeln!(uart, "[Green Tea] DUNITRD1 archive validated; files={}", count).ok()?;
        writeln!(uart, "[ARM-INITRD] shared immutable store: files={} payload={} bytes; zero-copy and repeated init OK", count, payload_bytes).ok()?;
        writeln!(uart, "[Green Tea] AArch64 archive ELF map/copy/permissions/destroy: images={}", inspected_elfs).ok()?;
    } else {
        writeln!(uart, "[Green Tea] no ARM archive; bootstrap only").ok()?;
    }
    memfs_smoke::run(&mut uart)?;
    vfs_smoke::run(&mut uart)?;
    user_space_smoke::run(pool, &mmu, hhdm, &mut uart)?;
    user_pins_smoke::run(pool, &mmu, hhdm, &mut uart)?;
    user_lazy_smoke::run_native(pool, &mmu, hhdm, &mut uart)?;
    user_lazy_range_smoke::run(pool, &mmu, hhdm, &mut uart)?;
    let mut pci_peripherals = [0; 5];
    pci_peripherals[0] = uart_phys;
    for (index, (_, phys)) in irq_config.pages().enumerate() {
        *pci_peripherals.get_mut(index + 1)? = phys;
    }
    virtio_ring_smoke::run(&mut uart)?;
    early_pci::prove(
        pci_config, entries,
        pci_dt::Range { base: dtb_lo, length: dtb_hi.checked_sub(dtb_lo)? },
        &pci_peripherals, &mut mmu, pool, &mut uart,
    )?;
    writeln!(uart, "[Green Tea] early memory online; no EL0 session").ok()?;
    early_irq::prove(irq_config, &mut uart)?;
    #[cfg(feature = "arm-secondary-probe")]
    {
        let cpus = topology.ok()?;
        if secondary::prove(cpus,irq_config.secondary_info(), entries,dtb_lo,dtb_hi,uart_phys,&mut mmu,pool,hhdm,&mut uart).is_none() {
            writeln!(uart,"[ARM-SECONDARY-FAIL] PSCI secondary qualification").ok()?;
            return None;
        }
    }
    early_irq::prove_clock(&mut uart)?;
    early_irq::prove_deadline_queue(&mut uart)?;
    #[cfg(feature="arm-el0-probe")]
    {
        if el0_smoke::run(entries,pool,&mmu,hhdm,&mut uart).is_none(){
            writeln!(uart,"[ARM-EL0-FAIL] private execution qualification").ok()?;
            return None;
        }
        // An explicitly tagged external VM fixture exercises real lower-EL
        // access faults and pin lifetime; ordinary bootstrap media do not
        // acquire a new executable service.
        let vm_fixture = archive_handoff::probe_module(b"dunit-el0-vm-fault",
            entries,hhdm,|va,pa,n|translated(va,pa,n,Probe::El1Read)).ok()?;
        if let Some(data)=vm_fixture {
            if user_vm_fault_smoke::run(data,pool,&mmu,hhdm,&mut uart).is_none() {
                writeln!(uart,"[ARM-EL0-FAIL] private VM fault/pin qualification").ok()?;
                return None;
            }
            // Reuse the exact external native byte load/store ELF, now
            // permitting only verified demand-zero fault continuation.
            if user_lazy_smoke::run_el0(data,pool,&mmu,hhdm,&mut uart).is_none() {
                writeln!(uart,"[ARM-EL0-FAIL] private demand-zero qualification").ok()?;
                return None;
            }
            if user_lazy_smoke::run_range_el0(data,pool,&mmu,hhdm,&mut uart).is_none() {
                writeln!(uart,"[ARM-EL0-FAIL] private lazy range protection qualification").ok()?;
                return None;
            }
        }
        if minimal_app_smoke::run(entries,pool,&mmu,hhdm,&mut uart).is_none(){
            writeln!(uart,"[ARM-APP-FAIL] private VFS static application qualification").ok()?;
            return None;
        }
        if switch_smoke::run(entries,pool,&mmu,hhdm,&mut uart).is_none(){
            writeln!(uart,"[ARM-EL0-FAIL] private two-root switch qualification").ok()?;
            return None;
        }
        if switch_smoke::run_sleep(entries,pool,&mmu,hhdm,&mut uart).is_none(){
            writeln!(uart,"[ARM-EL0-FAIL] private blocked deadline qualification").ok()?;
            return None;
        }
    }
    Some(())
}
