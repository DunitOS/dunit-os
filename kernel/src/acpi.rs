//! Boot-time ACPI discovery with temporary firmware mappings used for reads.
#[path = "clock/acpi.rs"]
mod tables;

pub(crate) use tables::ResetRegister;

use crate::memory::vmm;
use alloc::vec::Vec;

fn rsdp_physical() -> Option<u64> {
    extern "C" {
        fn hal_rsdp_address() -> u64;
    }
    let raw = unsafe { hal_rsdp_address() };
    // Limine revisions may expose RSDP as a physical address or an HHDM pointer.
    let physical = if raw >= 0xffff800000000000 {
        raw.checked_sub(vmm::get_hhdm_offset())?
    } else {
        raw
    };
    (physical != 0).then_some(physical)
}

fn firmware_bytes(address: u64, length: usize) -> Option<Vec<u8>> {
    if address == 0 || length == 0 || address.checked_add(length as u64)? > (1u64 << 52) {
        return None;
    }
    let mut result = Vec::new();
    result.try_reserve_exact(length).ok()?;
    let mapped = vmm::map_firmware_region(address as usize, length)?;
    for i in 0..length {
        result.push(unsafe { core::ptr::read_volatile((mapped + i) as *const u8) });
    }
    assert!(
        vmm::unmap_mmio_region(mapped, length),
        "firmware mapping retirement"
    );
    Some(result)
}

pub(crate) fn hpet_address() -> Option<u64> {
    tables::hpet_address(rsdp_physical()?, firmware_bytes)
}

pub(crate) fn i8042_present() -> Option<bool> {
    tables::i8042_present(rsdp_physical()?, firmware_bytes)
}

pub(crate) fn reset_register() -> Option<ResetRegister> {
    tables::reset_register(rsdp_physical()?, firmware_bytes)
}

pub(crate) fn aml_tables() -> Option<Vec<Vec<u8>>> {
    tables::aml_tables(rsdp_physical()?, firmware_bytes)
}

/// ACPI video firmware copy supplied by some AMD platforms.
pub(crate) fn vfct() -> Option<Vec<u8>> {
    tables::find_table(rsdp_physical()?, b"VFCT", firmware_bytes)
}

/// Complete ACPI advertisement only, with positive exact firmware map
/// coverage for every requested rounded page span. If any RSDP/root/child
/// pointer is unavailable or malformed, return unknown without scanning RAM.
pub(crate) fn wifi_dma_advertisement()->Option<(bool,bool)>{
    tables::wifi_dma_advertised(rsdp_physical()?,|address,length|{
        if !crate::memory::pmm::wifi_acpi_range_known(address,length){return None;}
        firmware_bytes(address,length)
    })
}
