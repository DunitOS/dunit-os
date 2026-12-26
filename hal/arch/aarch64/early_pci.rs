//! Native ECAM discovery at the single-CPU EL1 bootstrap boundary. Every
//! function mapping is temporary, privileged read-only Device memory.
//! Modern VirtIO capability metadata and BAR indicators are read selectively;
//! no BAR sizing, indirect access, config writes, register mapping or DMA.
use super::mmu::{translate, Mmu, Probe};
use super::pci_dt::{self, Bdf, Device, Error, Host, Range};
use crate::{boot_frames::PAGE_SIZE, pmm_pool::PhysicalMemoryManager, virtio_pci_caps as virtio};
use core::{fmt::Write, ptr};
use limine::memory_map::{Entry, EntryType};

// The same 2 MiB page-table branch as the UART/GIC, but its own leaf.
const ECAM_VA: usize = 0x30000;
const MAX_VIRTIO: usize = 32;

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

// A checked DWORD reader restricted to conventional config space, reachable
// only after the actual translation permissions have been proved.
struct ReadOnlyConfig(*const u32);
impl ReadOnlyConfig {
    fn read(&self, offset: u16) -> Option<u32> {
        if offset > 252 || offset & 3 != 0 {
            return None;
        }
        Some(u32::from_le(unsafe {
            ptr::read_volatile(self.0.add(usize::from(offset) / 4))
        }))
    }
}

fn with_config<T>(
    mmu: &mut Mmu<'_>,
    host: &Host,
    bdf: Bdf,
    read: impl FnOnce(&ReadOnlyConfig) -> Result<T, ()>,
) -> Result<T, ()> {
    let phys = usize::try_from(host.function_page(bdf).ok_or(())?).map_err(|_| ())?;
    unsafe { mmu.map_device_read_only(ECAM_VA, phys).ok_or(())? };
    let result = if translate(ECAM_VA, Probe::El1Read) == Some(phys)
        && translate(ECAM_VA, Probe::El1Write).is_none()
        && translate(ECAM_VA, Probe::El0Read).is_none()
    {
        read(&ReadOnlyConfig(ECAM_VA as *const u32))
    } else {
        Err(())
    };
    unsafe { mmu.unmap_device_read_only(ECAM_VA, phys).ok_or(())? };
    if translate(ECAM_VA, Probe::El1Read).is_some() {
        return Err(());
    }
    result
}

fn read_function(mmu: &mut Mmu<'_>, host: &Host, bdf: Bdf) -> Result<Option<Device>, ()> {
    with_config(mmu, host, bdf, |cfg| {
        let id = cfg.read(0).ok_or(())?;
        if matches!(id as u16, 0 | 0xffff) {
            Ok(None)
        } else {
            Ok(Device::decode(
                bdf,
                id,
                cfg.read(8).ok_or(())?,
                cfg.read(12).ok_or(())?,
            ))
        }
    })
}

fn inspect_modern(
    mmu: &mut Mmu<'_>,
    host: &Host,
    dev: Device,
    uart: &mut impl Write,
) -> Option<bool> {
    let caps = with_config(mmu, host, dev.bdf, |cfg| {
        Ok(virtio::discover(|offset| cfg.read(offset)))
    })
    .ok()?;
    match caps {
        Ok(caps) => {
            let mut candidates = 0;
            let mut unsupported = 0;
            for region in caps.regions() {
                let windows = host.windows().map(|w| virtio::Window {
                    io: w.space == pci_dt::Space::Io,
                    pci_base: w.pci.base,
                    cpu_base: w.cpu.base,
                    length: w.cpu.length,
                });
                let placement = virtio::placement(region, windows);
                if matches!(placement, virtio::Placement::Candidate { .. }) {
                    candidates += 1;
                } else {
                    unsupported += 1;
                }
                // A zero BAR (or any unverified window) stays unsupported.
                // Assigned candidates are metadata only: no BAR aperture size
                // has been proved and no address is used or mapped.
                writeln!(uart, "[Green Tea] VirtIO PCI cap {:04x} {:?} bar={} {:?} base={:#x} offset={:#x} length={:#x} multiplier={:?} placement={:?}",
                    dev.device, region.kind, region.bar_index, region.bar.kind, region.bar.base,
                    region.offset, region.length, region.notify_multiplier, placement).ok()?;
            }
            writeln!(
                uart,
                "[Green Tea] VirtIO PCI modern capset: device={:04x} common/notify/ISR found device_cfg={} candidates={} unsupported={} reserved_bar_skipped={}; BAR size unverified",
                dev.device, caps.has(virtio::RegionKind::Device), candidates, unsupported, caps.ignored_reserved_bar
            ).ok()?;
            Some(true)
        }
        Err(error) => {
            writeln!(
                uart,
                "[Green Tea] VirtIO PCI unsupported: device={:04x} reason={error:?}",
                dev.device
            )
            .ok()?;
            Some(false)
        }
    }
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
    let mut virtio_count = 0usize;
    let mut virtio_devices = [None; MAX_VIRTIO];
    let mut saved = 0usize;
    let mut reported = 0usize;
    let total = pci_dt::enumerate(
        &host,
        |bdf| read_function(mmu, &host, bdf),
        |d| {
            if d.vendor == virtio::VENDOR {
                virtio_count += 1;
                if let Some(slot) = virtio_devices.get_mut(saved) {
                    *slot = Some(d);
                    saved += 1;
                }
            }
            if reported < 64 {
                writeln!(uart, "[Green Tea] PCI ECAM device {:02x}:{:02x}.{} vendor={:04x} device={:04x} class={:02x}{:02x} prog_if={:02x}",
                    d.bdf.bus, d.bdf.device, d.bdf.function, d.vendor, d.device,
                    d.class, d.subclass, d.prog_if).map_err(|_| ())?;
                reported += 1;
            }
            Ok(())
        },
    ).ok()?;
    let mut modern = 0usize;
    for dev in virtio_devices.into_iter().flatten() {
        modern += usize::from(inspect_modern(mmu, &host, dev, uart)?);
    }
    if pool.available_memory() != baseline || translate(ECAM_VA, Probe::El1Read).is_some() {
        return None;
    }
    writeln!(uart, "[Green Tea] PCI ECAM read-only enumeration: devices={} virtio={} reported={}; mappings released; PMM unchanged",
        total, virtio_count, reported).ok()?;
    writeln!(uart, "[Green Tea] VirtIO PCI read-only discovery: complete={} inspected={} total={}; no BAR sizing/config writes/DMA",
        modern, saved, virtio_count).ok()
}
