//! Native, read-only identification from Linux DRM v6.12.
//! No device takeover, command submission, firmware loading or changes to scanout.
//! See ids.rs for upstream copyright and permission notices.
mod ids;

#[derive(Debug, PartialEq, Eq)]
struct Identification {
    family: &'static str,
    model: &'static str,
}

// Adapted from nouveau/nvkm/engine/device/base.c. A PCI product number
// is not a chipset number. Unknown chips never select a neighbouring engine.
fn nouveau_chip(boot0: u32) -> Option<&'static str> {
    let chip = if boot0 & 0x1f00_0000 != 0 {
        ((boot0 & 0x1ff0_0000) >> 20) as u16
    } else if boot0 & 0xff00_fff0 == 0x2000_4000 {
        if boot0 & 0x00f0_0000 != 0 { 5 } else { 4 }
    } else {
        return None;
    };
    ids::nouveau(chip)
}

fn identify(vendor: u16, device: u16, class: u8, subclass: u8, prog_if: u8,
            boot0: impl FnOnce() -> Option<u32>) -> Option<Identification> {
    if class != 3 || device == 0xffff {
        return None;
    }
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
            ("nouveau", boot0().and_then(nouveau_chip).unwrap_or("unidentified"))
        }
        _ => return None,
    };
    Some(Identification { family, model })
}

#[cfg(not(test))]
pub(super) fn discover() {
    use crate::{drivers::pci, serial::{write_hex8, write_hex16}, serial_write};
    pci::for_each_device(|dev| {
        let Some(gpu) = identify(dev.vendor_id, dev.device_id, dev.class_code, dev.subclass,
            dev.prog_if, || read_boot0(dev)) else { return };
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
    });
}

// Never resize BARs on a live display or enable memory decoding on a
// powered-down device. Register probing stays opt-in pending hardware tests.
#[cfg(all(not(test), feature = "nouveau-boot0-probe"))]
fn read_boot0(dev: crate::drivers::pci::PciDevice) -> Option<u32> {
    use crate::{drivers::pci::{self, PciBar}, hal, memory::vmm};
    let command = pci::command(dev);
    if command == u16::MAX || command & 2 == 0 || dev.function != 0 {
        return None;
    }
    let address = match pci::read_assigned_memory_bar(dev, 0)? {
        PciBar::Memory32(base) => base as usize,
        PciBar::Memory64(base) => usize::try_from(base).ok()?,
        _ => return None,
    };
    if address < 0x10_0000 || address & 4095 != 0 || address.checked_add(4096)? > 1usize << 52 {
        return None;
    }
    let mapping = vmm::map_mmio_region(address, 4)?;
    // SAFETY: BAR0 offset 0 is the aligned 32-bit PMC identification register.
    // The mapping is private to this synchronous probe and released below.
    let boot0 = unsafe { hal::mmio_read32(mapping as *const u32) };
    if !vmm::unmap_mmio_region(mapping, 4) {
        crate::serial_write("[DISPLAY] BOOT0 unmap failed\r\n");
        return None;
    }
    Some(boot0)
}

#[cfg(all(not(test), not(feature = "nouveau-boot0-probe")))]
fn read_boot0(_: crate::drivers::pci::PciDevice) -> Option<u32> { None }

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
            assert_eq!(nouveau_chip(boot0), Some(expected));
        }
        for word in [0, u32::MAX, 0x170000a1, 0x16f000a1] {
            assert_eq!(nouveau_chip(word), None);
        }
        assert_eq!(identify(0x10de, 0x2204, 3, 2, 0, || None).unwrap().model, "unidentified");
        assert_eq!(identify(0x10de, 0x2204, 3, 0, 0, || Some(0x172000a1)).unwrap().model, "GA102");
    }
    #[test]
    fn ignore_other_functions_before_bar_access() {
        for (class, sub) in [(4, 3), (0x0c, 3), (3, 0x80)] {
            assert!(identify(0x10de, 0x2204, class, sub, 0, || panic!()).is_none());
        }
    }
}
