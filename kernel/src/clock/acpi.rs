//! Bounded, checksum-validated ACPI discovery. Physical reads are supplied by
//! the boot mapper, so no firmware pointer becomes a static Rust reference.
use alloc::vec::Vec;
#[path = "pci_dma_advertisement.rs"]
mod dma_advertisement;
const HEADER: usize = 36;
const TABLE_LIMIT: usize = 2 * 1024 * 1024;
const MAX_AML_TABLES: usize = 64;
const MAX_AML_BYTES: usize = 8 * 1024 * 1024;
const MAX_ROOT_TABLE_ENTRIES: usize = 256;
fn u32_at(bytes: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        bytes.get(offset..offset + 4)?.try_into().ok()?,
    ))
}
fn u64_at(bytes: &[u8], offset: usize) -> Option<u64> {
    Some(u64::from_le_bytes(
        bytes.get(offset..offset + 8)?.try_into().ok()?,
    ))
}
fn checksum(bytes: &[u8]) -> bool {
    bytes.iter().fold(0u8, |sum, b| sum.wrapping_add(*b)) == 0
}
fn table(read: &mut impl FnMut(u64, usize) -> Option<Vec<u8>>, addr: u64) -> Option<Vec<u8>> {
    let header = read(addr, HEADER)?;
    let length = u32_at(&header, 4)? as usize;
    if !(HEADER..=TABLE_LIMIT).contains(&length) {
        return None;
    }
    let bytes = read(addr, length)?;
    if bytes.len() != length || !checksum(&bytes) {
        return None;
    }
    Some(bytes)
}
fn root_table_entries(
    rsdp: u64,
    read: &mut impl FnMut(u64, usize) -> Option<Vec<u8>>,
) -> Option<(u64, Vec<u8>, usize)> {
    let base = read(rsdp, 20)?;
    if base.get(..8)? != b"RSD PTR " || !checksum(&base) {
        return None;
    }
    let mut root = u32_at(&base, 16)? as u64;
    let mut stride = 4;
    if *base.get(15)? >= 2 {
        let header = read(rsdp, HEADER)?;
        let length = u32_at(&header, 20)? as usize;
        if !(HEADER..=4096).contains(&length) {
            return None;
        }
        let extended = read(rsdp, length)?;
        if extended.len() != length || !checksum(&extended) {
            return None;
        }
        let xsdt = u64_at(&extended, 24)?;
        if xsdt != 0 {
            root = xsdt;
            stride = 8;
        }
    }
    if root == 0 {
        return None;
    }
    let root_address=root;
    let root = table(read, root_address)?;
    if &root[..4] != if stride == 8 { b"XSDT" } else { b"RSDT" }
        || (root.len() - HEADER) % stride != 0
    {
        return None;
    }
    Some((root_address, root, stride))
}

/// A complete stable validated ACPI root/child inventory only. Caller
/// supplies a positive firmware-range reader, not a general memory access.
/// DMAR/IVRS presence or absence remains advertisement, never DMA proof.
pub(super) fn wifi_dma_advertised(rsdp:u64,mut read:impl FnMut(u64,usize)->Option<Vec<u8>>)->Option<(bool,bool)>{
    let (address,root,_)=root_table_entries(rsdp,&mut read)?;
    let (again_addr,again,_)=root_table_entries(rsdp,&mut read)?;
    if address!=again_addr||root!=again{return None;}
    let ad=dma_advertisement::observe(address,&root,&mut read).ok()?;
    // Runtime domain is deliberately Unknown in this inventory model.
    let dma_advertisement::RuntimeDomain::Unknown=ad.domain();
    Some((ad.dmar_tables!=0,ad.ivrs_tables!=0))
}

fn entry_addr(pointer: &[u8], stride: usize) -> Option<u64> {
    if stride == 8 {
        u64_at(pointer, 0)
    } else {
        Some(u32_at(pointer, 0)? as u64)
    }
}

/// Find a checked table through an ACPI 1 RSDT or ACPI 2+ XSDT.
pub(super) fn find_table(
    rsdp: u64,
    signature: &[u8; 4],
    mut read: impl FnMut(u64, usize) -> Option<Vec<u8>>,
) -> Option<Vec<u8>> {
    let (_, root, stride) = root_table_entries(rsdp, &mut read)?;
    for pointer in root[HEADER..].chunks_exact(stride) {
        let addr = entry_addr(pointer, stride)?;
        let Some(header) = read(addr, HEADER) else {
            continue;
        };
        if header.get(..4) != Some(signature) {
            continue;
        }
        let bytes = table(&mut read, addr)?;
        return (bytes.get(..4) == Some(signature)).then_some(bytes);
    }
    None
}

/// Collect DSDT and SSDTs or reject an incomplete AML namespace.
pub(super) fn aml_tables(
    rsdp: u64,
    mut read: impl FnMut(u64, usize) -> Option<Vec<u8>>,
) -> Option<Vec<Vec<u8>>> {
    let (_, root, stride) = root_table_entries(rsdp, &mut read)?;
    let count = (root.len() - HEADER) / stride;
    if count > MAX_ROOT_TABLE_ENTRIES {
        return None;
    }
    let mut seen = Vec::new();
    seen.try_reserve_exact(count).ok()?;
    let mut out = Vec::new();
    out.try_reserve_exact(MAX_AML_TABLES).ok()?;
    let mut total_bytes = 0;
    let mut dsdt_addr = None;

    for pointer in root[HEADER..].chunks_exact(stride) {
        let addr = entry_addr(pointer, stride)?;
        if seen.contains(&addr) {
            continue;
        }
        seen.push(addr);
        let header = read(addr, HEADER)?;
        match header.get(..4)? {
            b"FACP" => {
                let facp = table(&mut read, addr).filter(|bytes| bytes.starts_with(b"FACP"))?;
                let extended = if facp.len() >= 148 && facp[8] >= 2 {
                    u64_at(&facp, 140)?
                } else {
                    0
                };
                let target = if extended == 0 {
                    u64::from(u32_at(&facp, 40)?)
                } else {
                    extended
                };
                if dsdt_addr.is_some_and(|previous| previous != target) {
                    return None;
                }
                dsdt_addr = Some(target);
            }
            b"SSDT" => {
                if out.len() == MAX_AML_TABLES - 1 {
                    return None;
                }
                let ssdt = table(&mut read, addr).filter(|bytes| bytes.starts_with(b"SSDT"))?;
                total_bytes += ssdt.len();
                if total_bytes > MAX_AML_BYTES {
                    return None;
                }
                out.push(ssdt);
            }
            _ => {}
        }
    }
    let dsdt = table(&mut read, dsdt_addr?).filter(|bytes| bytes.starts_with(b"DSDT"))?;
    if total_bytes + dsdt.len() > MAX_AML_BYTES {
        return None;
    }
    out.insert(0, dsdt);
    Some(out)
}

pub(super) fn hpet_address(
    rsdp: u64,
    read: impl FnMut(u64, usize) -> Option<Vec<u8>>,
) -> Option<u64> {
    let bytes = find_table(rsdp, b"HPET", read)?;
    // Generic address: system memory, zero bit offset. HPET register
    // accesses have their own fixed widths defined by the hardware spec.
    if bytes.len() < 56 || bytes[40] != 0 || bytes[42] != 0 {
        return None;
    }
    let address = u64_at(&bytes, 44)?;
    (address != 0 && address & 7 == 0 && address < (1u64 << 52)).then_some(address)
}

/// The IA-PC boot architecture's 8042 bit is defined starting with FADT
/// revision 3 (ACPI 2.0).
/// A clear 8042 bit in a checked later FADT explicitly removes legacy I/O
/// ports 0x60/0x64 from our boot path. Older/unknown firmware is not evidence
/// of absence.
pub(super) fn i8042_present(
    rsdp: u64,
    read: impl FnMut(u64, usize) -> Option<Vec<u8>>,
) -> Option<bool> {
    let bytes = find_table(rsdp, b"FACP", read)?;
    // Older layouts do not define bit 1. Do not mask their legacy path.
    if bytes.len() < 116 || bytes[8] < 3 {
        return None;
    }
    let flags = u16::from_le_bytes(bytes[109..111].try_into().ok()?);
    Some(flags & (1 << 1) != 0)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ResetRegister {
    pub(crate) port: u16,
    pub(crate) value: u8,
}

pub(super) fn reset_register(
    rsdp: u64,
    read: impl FnMut(u64, usize) -> Option<Vec<u8>>,
) -> Option<ResetRegister> {
    const RESET_REG_SUP: u32 = 1 << 10;
    const SYSTEM_IO: u8 = 1;
    let bytes = find_table(rsdp, b"FACP", read)?;
    if bytes.len() < 129 || bytes[8] < 2 || u32_at(&bytes, 112)? & RESET_REG_SUP == 0 {
        return None;
    }
    // Accept a byte System I/O GAS. Access size 0 leaves the size undefined.
    if bytes[116] != SYSTEM_IO || bytes[117] != 8 || bytes[118] != 0 || bytes[119] > 1 {
        return None;
    }
    let port = u16::try_from(u64_at(&bytes, 120)?).ok()?;
    (port != 0).then_some(ResetRegister {
        port,
        value: bytes[128],
    })
}
