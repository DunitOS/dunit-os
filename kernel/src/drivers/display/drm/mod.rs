//! Native, read-only identification from Linux DRM v6.12.
//! No device takeover, command submission, firmware loading or changes to scanout.
//! See ids.rs for upstream copyright and permission notices.
mod amd;
mod ids;
#[cfg(any(test, feature = "intel-gmdid-probe"))]
mod xe;

// Linux Nouveau chooses each subsystem independently. The names identify
// upstream constructors, never callable pointers or proof of engine support.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Nouveau {
    model: &'static str,
    gr: Option<&'static str>,
    disp: Option<&'static str>,
    mmu: Option<&'static str>,
    fifo: Option<&'static str>,
    gsp: Option<&'static str>,
}

#[derive(Debug, PartialEq, Eq)]
struct Identification {
    family: &'static str,
    nouveau: Option<Nouveau>,
    model: &'static str,
}

// Adapted from nouveau/nvkm/engine/device/base.c. A PCI product number
// is not a chipset number. Unknown chips never select a neighbouring engine.
fn nouveau_chip((boot0, boot1): (u32, u32)) -> Option<Nouveau> {
    let chip = if boot0 & 0x1f00_0000 != 0 {
        ((boot0 & 0x1ff0_0000) >> 20) as u16
    } else if boot0 & 0xff00_fff0 == 0x2000_4000 {
        if boot0 & 0x00f0_0000 != 0 { 5 } else { 4 }
    } else {
        return None;
    };
    // Nouveau excludes Turing and newer vGPUs before engine setup.
    if chip >= 0x160 && boot1 & 0x0003_0000 != 0 { return None; }
    ids::nouveau(chip)
}

fn identify(vendor: u16, device: u16, class: u8, subclass: u8, prog_if: u8,
            boot: impl FnOnce() -> Option<(u32, u32)>) -> Option<Identification> {
    if class != 3 || device == 0xffff {
        return None;
    }
    let mut nouveau = None;
    let (family, model) = match vendor {
        0x1002 if ids::radeon(device).is_none() => {
            let model = match ids::amd(device) {
                Some(name) => name,
                // amdgpu's wildcard requires on-device IP discovery.
                None if matches!(subclass, 0 | 0x80) && prog_if == 0 => "IP discovery required",
                None => return None,
            };
            ("amdgpu", model)
        }
        0x8086 => ("intel", ids::intel(device)?),
        0x10de if matches!(subclass, 0 | 2) => {
            nouveau = boot().and_then(nouveau_chip);
            ("nouveau", nouveau.map_or("unidentified", |chip| chip.model))
        }
        _ => return None,
    };
    Some(Identification { family, model, nouveau })
}

#[cfg(not(test))]
pub(super) fn discover() {
    use crate::{drivers::pci, serial::{write_hex8, write_hex16}, serial_write};
    let mut vfct = None;
    pci::for_each_device(|dev| {
        let Some(gpu) = identify(dev.vendor_id, dev.device_id, dev.class_code, dev.subclass,
            dev.prog_if, || read_boot(dev)) else { return };
        serial_write("[DISPLAY] probe ");
        write_hex8(dev.bus);
        serial_write(":");
        write_hex8(dev.device);
        serial_write(".");
        write_hex8(dev.function);
        serial_write(" ");
        write_hex16(dev.vendor_id);
        serial_write(":");
        write_hex16(dev.device_id);
        serial_write(" ");
        serial_write(gpu.family);
        serial_write(" ");
        serial_write(gpu.model);
        serial_write(" (identification only)\r\n");
        let bdf = [dev.bus, dev.device, dev.function];
        if dev.vendor_id == 0x1002 {
            // At most one ACPI walk, even with multiple AMD adapters.
            let table = vfct.get_or_insert_with(crate::acpi::vfct);
            if let Some(rom) = table.as_deref().and_then(|bytes| amd::lookup(bytes, bdf, dev.device_id)) {
                crate::serial::write_record(|out| {
                    let _ = write!(out, "[DISPLAY] ATOM firmware={:08x} paths={}\r\n",
                        rom.revision, rom.paths.len() / 16);
                    for (object, encoder, tag) in rom.routes().take(16) {
                        let _ = write!(out, "[DISPLAY] ATOM object={object:04x} encoder={encoder:04x} tag={tag:04x}\r\n");
                    }
                });
            }
        }
        #[cfg(feature = "intel-gmdid-probe")]
        if dev.vendor_id == 0x8086 && xe::integrated_gmdid(gpu.model, bdf) {
            if let Some((ip, arch, release, revision)) =
                read_bar0(dev, xe::GMD_ID).and_then(xe::graphics_ip)
            {
                crate::serial::write_record(|out| {
                    let _ = write!(out, "[DISPLAY] Intel graphics {ip} {arch}.{release} rev={revision}\r\n");
                });
            }
        }
        if let Some(nv) = gpu.nouveau {
            crate::serial::write_record(|out| {
                let _ = write!(out, "[DISPLAY] Nouveau descriptors gr={} disp={} mmu={} fifo={} gsp={}\r\n",
                    nv.gr.unwrap_or("-"), nv.disp.unwrap_or("-"), nv.mmu.unwrap_or("-"),
                    nv.fifo.unwrap_or("-"), nv.gsp.unwrap_or("-"));
            });
        }
    });
}

// Never resize BARs on a live display or enable memory decoding on a
// powered-down device. Register probing stays opt-in pending hardware tests.
#[cfg(all(not(test), any(feature = "nouveau-boot0-probe", feature = "intel-gmdid-probe")))]
fn read_bar0(dev: crate::drivers::pci::PciDevice, offset: usize) -> Option<u32> {
    use crate::{drivers::pci::{self, PciBar}, hal, memory::vmm};
    if offset > 4092 || offset & 3 != 0 || dev.function != 0 { return None; }
    let command = pci::command(dev);
    if command == u16::MAX || command & 2 == 0 { return None; }
    let address = match pci::read_assigned_memory_bar(dev, 0)? {
        PciBar::Memory32(base) => base as usize,
        PciBar::Memory64(base) => usize::try_from(base).ok()?,
        _ => return None,
    };
    if address < 0x10_0000 || address & 4095 != 0 || address.checked_add(4096)? > 1usize << 52 {
        return None;
    }
    let mapping = vmm::map_mmio_region(address, 4096)?;
    // SAFETY: the aligned register is entirely within this private page.
    let value = unsafe { hal::mmio_read32((mapping + offset) as *const u32) };
    if !vmm::unmap_mmio_region(mapping, 4096) {
        crate::serial_write("[DISPLAY] BAR0 probe unmap failed\r\n");
        return None;
    }
    Some(value)
}

#[cfg(all(not(test), feature = "nouveau-boot0-probe"))]
fn read_boot(dev: crate::drivers::pci::PciDevice) -> Option<(u32, u32)> {
    let boot0 = read_bar0(dev, 0)?;
    let boot1 = if (boot0 & 0x1ff0_0000) >= 0x1600_0000 { read_bar0(dev, 4)? } else { 0 };
    Some((boot0, boot1))
}

#[cfg(all(not(test), not(feature = "nouveau-boot0-probe")))]
fn read_boot(_: crate::drivers::pci::PciDevice) -> Option<(u32, u32)> { None }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pci_families_never_touch_nvidia_registers() {
        let probe = |v, d| identify(v, d, 3, 0, 0, || panic!("unexpected register read"));
        assert_eq!(probe(0x1002, 0x73bf).unwrap().model, "SIENNA_CICHLID");
        assert_eq!(probe(0x1002, 0x744c).unwrap().model, "IP discovery required");
        assert!(probe(0x1002, 0x4354).is_none());
        assert_eq!(probe(0x8086, 0x56a0).unwrap().model, "DG2_G10");
        assert!(probe(0x8086, 0xdead).is_none());
        assert!(probe(0x1af4, 0x1050).is_none());
        assert!(probe(0x1234, 0x1111).is_none());
    }
    #[test]
    fn nouveau_requires_an_actual_chipset_match() {
        for (boot0, expected) in [(0x20004000, "NV04"), (0x20104000, "NV05"),
            (0x162000a1, "TU102"), (0x172000a1, "GA102"), (0x192000a1, "AD102")] {
            assert_eq!(nouveau_chip((boot0, 0)).map(|chip| chip.model), Some(expected));
        }
        for word in [0, u32::MAX, 0x170000a1, 0x16f000a1] {
            assert_eq!(nouveau_chip((word, 0)), None);
        }
        assert_eq!(identify(0x10de, 0x2204, 3, 2, 0, || None).unwrap().model, "unidentified");
        assert_eq!(identify(0x10de, 0x2204, 3, 0, 0, || Some((0x172000a1, 0))).unwrap().model, "GA102");
    }
    #[test]
    fn nouveau_generation_specific_dispatch_and_vgpu_limit() {
        let ga = nouveau_chip((0x172000a1, 0)).unwrap();
        let ad = nouveau_chip((0x192000a1, 0)).unwrap();
        assert_eq!(ga.gr, Some("ga102_gr_new"));
        assert_eq!(ad.gr, Some("ad102_gr_new"));
        assert_eq!(ga.mmu, Some("tu102_mmu_new"));
        assert_eq!(ga.mmu, ad.mmu);
        assert_eq!(ga.fifo, ad.fifo);
        assert_ne!(ga.gsp, ad.gsp);
        assert_eq!(nouveau_chip((0x162000a1, 0x10000)), None);
        assert_eq!(nouveau_chip((0x192000a1, 0x20000)), None);
        assert!(nouveau_chip((0x132000a1, 0x30000)).is_some());
    }
    #[test]
    fn ignore_other_functions_before_bar_access() {
        for (class, sub) in [(4, 3), (0x0c, 3), (3, 0x80)] {
            assert!(identify(0x10de, 0x2204, class, sub, 0, || panic!()).is_none());
        }
    }
}
