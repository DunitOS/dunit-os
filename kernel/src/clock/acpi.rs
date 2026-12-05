//! Bounded, checksum-validated ACPI discovery. Physical reads are supplied by
//! the boot mapper, so no firmware pointer becomes a static Rust reference.
use alloc::vec::Vec;
const HEADER: usize = 36;
const TABLE_LIMIT: usize = 1024 * 1024;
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
/// Find a checked table through an ACPI 1 RSDT or ACPI 2+ XSDT.
fn find_table(
    rsdp: u64,
    signature: &[u8; 4],
    mut read: impl FnMut(u64, usize) -> Option<Vec<u8>>,
) -> Option<Vec<u8>> {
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
    let root = table(&mut read, root)?;
    if &root[..4] != if stride == 8 { b"XSDT" } else { b"RSDT" }
        || (root.len() - HEADER) % stride != 0
    {
        return None;
    }
    for pointer in root[HEADER..].chunks_exact(stride) {
        let addr = if stride == 8 {
            u64_at(pointer, 0)?
        } else {
            u32_at(pointer, 0)? as u64
        };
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
