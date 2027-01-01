// Linux v6.12 amdgpu_bios.c
/*
 * Copyright 2008 Advanced Micro Devices, Inc.
 * Copyright 2008 Red Hat Inc.
 * Copyright 2009 Jerome Glisse.
 *
 * Permission is hereby granted, free of charge, to any person obtaining a
 * copy of this software and associated documentation files (the "Software"),
 * to deal in the Software without restriction, including without limitation
 * the rights to use, copy, modify, merge, publish, distribute, sublicense,
 * and/or sell copies of the Software, and to permit persons to whom the
 * Software is furnished to do so, subject to the following conditions:
 *
 * The above copyright notice and this permission notice shall be included in
 * all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 * IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 * FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT.  IN NO EVENT SHALL
 * THE COPYRIGHT HOLDER(S) OR AUTHOR(S) BE LIABLE FOR ANY CLAIM, DAMAGES OR
 * OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE,
 * ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR
 * OTHER DEALINGS IN THE SOFTWARE.
 *
 * Authors: Dave Airlie
 *          Alex Deucher
 *          Jerome Glisse
 */
// Linux v6.12 atombios.h
/*
 * Copyright 2006-2007 Advanced Micro Devices, Inc.
 *
 * Permission is hereby granted, free of charge, to any person obtaining a
 * copy of this software and associated documentation files (the "Software"),
 * to deal in the Software without restriction, including without limitation
 * the rights to use, copy, modify, merge, publish, distribute, sublicense,
 * and/or sell copies of the Software, and to permit persons to whom the
 * Software is furnished to do so, subject to the following conditions:
 *
 * The above copyright notice and this permission notice shall be included in
 * all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 * IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 * FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT.  IN NO EVENT SHALL
 * THE COPYRIGHT HOLDER(S) OR AUTHOR(S) BE LIABLE FOR ANY CLAIM, DAMAGES OR
 * OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE,
 * ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR
 * OTHER DEALINGS IN THE SOFTWARE.
 */
// Linux v6.12 atomfirmware.h
/****************************************************************************\
*
*  File Name      atomfirmware.h
*  Project        This is an interface header file between atombios and OS GPU drivers for SoC15 products
*
*  Description    header file of general definitions for OS and pre-OS video drivers
*
*  Copyright 2014 Advanced Micro Devices, Inc.
*
* Permission is hereby granted, free of charge, to any person obtaining a copy of this software
* and associated documentation files (the "Software"), to deal in the Software without restriction,
* including without limitation the rights to use, copy, modify, merge, publish, distribute, sublicense,
* and/or sell copies of the Software, and to permit persons to whom the Software is furnished to do so,
* subject to the following conditions:
*
* The above copyright notice and this permission notice shall be included in all copies or substantial
* portions of the Software.
*
* THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
* IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
* FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT.  IN NO EVENT SHALL
* THE COPYRIGHT HOLDER(S) OR AUTHOR(S) BE LIABLE FOR ANY CLAIM, DAMAGES OR
* OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE,
* ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR
* OTHER DEALINGS IN THE SOFTWARE.
*
\****************************************************************************/
// Adapted from amdgpu_acpi_vfct_bios and check_atom_bios. ACPI supplies
// a verified VFCT copy. The firmware remains data and is never executed.
const VFCT_HEADER: usize = 0x4c;
const IMAGE_HEADER: usize = 28;

fn word(bytes: &[u8], offset: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(offset..offset + 2)?.try_into().ok()?))
}

fn dword(bytes: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(offset..offset + 4)?.try_into().ok()?))
}

fn table(rom: &[u8], pointer: u16) -> Option<&[u8]> {
    if pointer == 0 { return None; }
    let bytes = rom.get(pointer as usize..)?;
    let len = word(bytes, 0)? as usize;
    if len < 4 { return None; }
    bytes.get(..len)
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Atom<'a> {
    pub revision: u32,
    pub paths: &'a [u8],
}

impl Atom<'_> {
    // Shared fields of atom_display_object_path_v2 and v3. A path is a
    // firmware route, not evidence that a monitor is plugged in.
    pub fn routes(&self) -> impl Iterator<Item = (u16, u16, u16)> + '_ {
        self.paths.chunks_exact(16).map(|p| {
            (u16::from_le_bytes([p[0], p[1]]), u16::from_le_bytes([p[4], p[5]]),
             u16::from_le_bytes([p[12], p[13]]))
        })
    }
}

fn parse_rom(rom: &[u8]) -> Option<Atom<'_>> {
    if !rom.starts_with(&[0x55, 0xaa]) { return None; }
    let header = table(rom, word(rom, 0x48)?)?;
    if !matches!(header.get(4..8)?, b"ATOM" | b"MOTA") { return None; }
    let master = table(rom, word(header, 0x20)?)?;
    // Only the SoC15 data directory layout and the two specified display
    // table versions have been ported. Reject unrelated older layouts.
    if master[2..4] != [2, 1] { return None; }
    let firmware = table(rom, word(master, 4 + 2 * 4)?)?;
    if firmware[2] != 3 { return None; }
    let revision = dword(firmware, 4)?;
    let display = word(master, 4 + 2 * 22)?;
    let paths = if display == 0 {
        &[][..]
    } else {
        let info = table(rom, display)?;
        if info[2] != 1 || !matches!(info[3], 4 | 5) { return None; }
        info.get(8..8 + usize::from(*info.get(6)?) * 16)?
    };
    Some(Atom { revision, paths })
}

pub(super) fn lookup(vfct: &[u8], bdf: [u8; 3], device: u16) -> Option<Atom<'_>> {
    if !vfct.starts_with(b"VFCT") || dword(vfct, 4)? as usize != vfct.len() {
        return None;
    }
    let start = dword(vfct, 0x34)? as usize;
    let library = dword(vfct, 0x38)? as usize;
    if start < VFCT_HEADER { return None; }
    let end = if library > start { library } else { vfct.len() };
    let mut images = vfct.get(start..end)?;
    while !images.is_empty() {
        let header = images.get(..IMAGE_HEADER)?;
        let length = dword(header, 24)? as usize;
        let payload = &images[IMAGE_HEADER..];
        let image = payload.get(..length)?;
        if length != 0 && word(header, 12)? == 0x1002 && word(header, 14)? == device
            && [dword(header, 0)?, dword(header, 4)?, dword(header, 8)?] == bdf.map(u32::from)
        {
            return parse_rom(image);
        }
        images = &payload[length..];
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Vec<u8> {
        let offset = VFCT_HEADER + IMAGE_HEADER * 2;
        let mut bytes = vec![0; offset + 320];
        let len = bytes.len() as u32;
        bytes[..4].copy_from_slice(b"VFCT");
        bytes[4..8].copy_from_slice(&len.to_le_bytes());
        bytes[0x34] = VFCT_HEADER as u8;
        let entry = &mut bytes[VFCT_HEADER + IMAGE_HEADER..];
        entry[4] = 3;
        entry[12..16].copy_from_slice(&[2, 16, 0xbf, 0x73]);
        entry[24..28].copy_from_slice(&320u32.to_le_bytes());
        let rom = &mut entry[28..];
        rom[..2].copy_from_slice(&[0x55, 0xaa]);
        rom[0x48] = 80;
        rom[80..88].copy_from_slice(b"\x28\x00\x02\x02ATOM");
        rom[112] = 128;
        rom[128..132].copy_from_slice(&[74, 0, 2, 1]);
        rom[140] = 208;
        rom[176] = 240;
        rom[208..216].copy_from_slice(&[32, 0, 3, 1, 4, 3, 2, 1]);
        rom[240..248].copy_from_slice(&[24, 0, 1, 5, 1, 0, 1, 0]);
        rom[248..254].copy_from_slice(&[0x13, 0x31, 0, 0, 0x20, 0x21]);
        rom[260] = 1;
        bytes
    }

    #[test]
    fn exact_pci_match_and_bounded_display_routes() {
        let mut data = fixture();
        assert!(lookup(&data, [0, 4, 0], 0x73bf).is_none());
        assert!(lookup(&data, [0, 3, 0], 0x73be).is_none());
        let info = lookup(&data, [0, 3, 0], 0x73bf).unwrap();
        assert_eq!(info.revision, 0x01020304);
        assert!(info.routes().eq([(0x3113, 0x2120, 1)]));
        let offset = VFCT_HEADER + 2 * IMAGE_HEADER;
        data[offset + 84..offset + 88].copy_from_slice(b"MOTA");
        data[offset + 243] = 4;
        assert!(lookup(&data, [0, 3, 0], 0x73bf).is_some());
        data[offset + 246] = 2;
        assert!(lookup(&data, [0, 3, 0], 0x73bf).is_none());
    }

    #[test]
    fn truncated_images_and_bad_offsets_are_rejected() {
        let mut data = fixture();
        for n in 8..data.len() {
            data[4..8].copy_from_slice(&(n as u32).to_le_bytes());
            assert!(lookup(&data[..n], [0, 3, 0], 0x73bf).is_none());
        }
        let offset = VFCT_HEADER + 2 * IMAGE_HEADER;
        for pos in [0x34, offset + 0x48, offset + 112, offset + 140, offset + 176] {
            let mut data = fixture();
            data[pos..pos+2].fill(0xff);
            assert!(lookup(&data, [0, 3, 0], 0x73bf).is_none());
        }
    }
}
