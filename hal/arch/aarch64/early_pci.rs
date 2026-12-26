//! Native ECAM discovery at the single-CPU EL1 bootstrap boundary. Only the
//! first 3 header dwords are read. Every function mapping is temporary,
//! privileged read-only Device memory; no BARs, config writes or DMA.
use super::mmu::{translate, Mmu, Probe};
use super::pci_dt::{self, Bdf, Device, Error, Host, Range};
use crate::{boot_frames::PAGE_SIZE, pmm_pool::PhysicalMemoryManager};
use core::{fmt::Write, ptr};
use limine::memory_map::{Entry, EntryType};

// The same 2 MiB page-table branch as the UART/GIC, but its own leaf.
const ECAM_VA: usize = 0x30000;
const VIRTIO_VENDOR: u16 = 0x1af4;

fn permitted(host: &Host, entries: &[&Entry], dtb: Range, peripherals: &[usize]) -> bool {
    let mmio = |range: Range, allow_framebuffer: bool| {
        !range.overlaps(dtb)
            && !peripherals
                .iter()
                .copied()
                .filter(|&base| base != 0)
                .any(|base| {
                    range.overlaps(Range {
                        base: base as u64,
                        length: PAGE_SIZE as u64,
                    })
                })
            && !entries.iter().any(|entry| {
                entry.length != 0
                    && entry.entry_type != EntryType::RESERVED
                    && !(allow_framebuffer && entry.entry_type == EntryType::FRAMEBUFFER)
                    && range.overlaps(Range {
                        base: entry.base,
                        length: entry.length,
                    })
            })
    };
    // Config space cannot overlap the framebuffer, RAM or other peripherals.
    // The described outbound BAR windows may legitimately contain an existing
    // framebuffer; no window is mapped or used for device access in this stage.
    mmio(host.ecam, false) && host.windows().all(|w| mmio(w.cpu, true))
}

fn read_function(mmu: &mut Mmu<'_>, host: &Host, bdf: Bdf) -> Result<Option<Device>, ()> {
    let phys = usize::try_from(host.function_page(bdf).ok_or(())?).map_err(|_| ())?;
    unsafe { mmu.map_device_read_only(ECAM_VA, phys).ok_or(())? };
    // Prove the actual translation permissions before touching MMIO.
    let result = if translate(ECAM_VA, Probe::El1Read) == Some(phys)
        && translate(ECAM_VA, Probe::El1Write).is_none()
        && translate(ECAM_VA, Probe::El0Read).is_none()
    {
        let header = ECAM_VA as *const u32;
        // The entire function page is mapped; offsets 0, 8, 12 are aligned
        // little-endian configuration dwords. Never read a BAR.
        let id = u32::from_le(unsafe { ptr::read_volatile(header) });
        if matches!(id as u16, 0 | 0xffff) {
            Ok(None)
        } else {
            let class = u32::from_le(unsafe { ptr::read_volatile(header.add(2)) });
            let kind = u32::from_le(unsafe { ptr::read_volatile(header.add(3)) });
            Ok(Device::decode(bdf, id, class, kind))
        }
    } else {
        Err(())
    };
    unsafe { mmu.unmap_device_read_only(ECAM_VA, phys).ok_or(())? };
    if translate(ECAM_VA, Probe::El1Read).is_some() {
        return Err(());
    }
    result
}

pub(super) fn prove(
    discovery: Result<Option<Host>, Error>,
    entries: &[&Entry],
    dtb: Range,
    peripherals: &[usize],
    mmu: &mut Mmu<'_>,
    pool: &PhysicalMemoryManager,
    uart: &mut impl Write,
) -> Option<()> {
    let host = match discovery {
        Ok(Some(host)) => host,
        Ok(None) => {
            writeln!(uart, "[Green Tea] PCI ECAM unavailable").ok()?;
            return Some(());
        }
        Err(error) => {
            writeln!(uart, "[Green Tea] PCI ECAM rejected: {error:?}").ok()?;
            return Some(());
        }
    };
    if !permitted(&host, entries, dtb, peripherals) {
        writeln!(
            uart,
            "[Green Tea] PCI ECAM rejected: overlapping platform resources"
        )
        .ok()?;
        return Some(());
    }
    writeln!(
        uart,
        "[Green Tea] PCI ECAM host: base={:#x} size={:#x} buses={}..{} windows={}",
        host.ecam.base,
        host.ecam.length,
        host.first_bus,
        host.last_bus,
        host.windows().count()
    )
    .ok()?;
    for w in host.windows() {
        writeln!(
            uart,
            "[Green Tea] PCI ECAM window: {:?} prefetch={} pci={:#x} cpu={:#x} size={:#x}",
            w.space, w.prefetch, w.pci.base, w.cpu.base, w.cpu.length
        )
        .ok()?;
    }
    let baseline = pool.available_memory();
    let mut virtio = 0usize;
    let mut reported = 0usize;
    let total = pci_dt::enumerate(
        &host,
        |bdf| read_function(mmu, &host, bdf),
        |d| {
            if d.vendor == VIRTIO_VENDOR { virtio += 1; }
            if reported < 64 {
                writeln!(uart, "[Green Tea] PCI ECAM device {:02x}:{:02x}.{} vendor={:04x} device={:04x} class={:02x}{:02x} prog_if={:02x}",
                    d.bdf.bus, d.bdf.device, d.bdf.function, d.vendor, d.device,
                    d.class, d.subclass, d.prog_if).map_err(|_| ())?;
                reported += 1;
            }
            Ok(())
        },
    ).ok()?;
    if pool.available_memory() != baseline || translate(ECAM_VA, Probe::El1Read).is_some() {
        return None;
    }
    writeln!(uart, "[Green Tea] PCI ECAM read-only enumeration: devices={} virtio={} reported={}; mappings released; PMM unchanged",
        total, virtio, reported).ok()
}
