/*
 * Copyright (c) 2006 Luc Verhaegen (quirks list)
 * Copyright (c) 2007-2008 Intel Corporation
 *   Jesse Barnes <jesse.barnes@intel.com>
 * Copyright 2010 Red Hat, Inc.
 *
 * DDC probing routines (drm_ddc_read & drm_do_probe_ddc_edid) originally from
 * FB layer.
 *   Copyright (C) 2006 Dennis Munsie <dmunsie@cecropia.com>
 *
 * Permission is hereby granted, free of charge, to any person obtaining a
 * copy of this software and associated documentation files (the "Software"),
 * to deal in the Software without restriction, including without limitation
 * the rights to use, copy, modify, merge, publish, distribute, sub license,
 * and/or sell copies of the Software, and to permit persons to whom the
 * Software is furnished to do so, subject to the following conditions:
 *
 * The above copyright notice and this permission notice (including the
 * next paragraph) shall be included in all copies or substantial portions
 * of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 * IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 * FITNESS FOR A PARTICULAR PURPOSE AND NON-INFRINGEMENT. IN NO EVENT SHALL
 * THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
 * LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING
 * FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER
 * DEALINGS IN THE SOFTWARE.
 */
// Adapted from Linux v6.12 drivers/gpu/drm/drm_edid.c, edid_block_check
// and drm_mode_detailed. Only the base block's preferred progressive timing
// is consumed. Do not repair corrupt headers or interpret extension blocks.
use super::Mode;

pub(super) fn preferred(data: &[u8]) -> Option<Mode> {
    let base = data.get(..128)?;
    if base[..8] != [0, 255, 255, 255, 255, 255, 255, 0]
        || base.iter().fold(0u8, |sum, &b| sum.wrapping_add(b)) != 0
        || base[18] != 1
        || base[24] & 2 == 0
    {
        return None;
    }
    let d = &base[54..72];
    if u16::from_le_bytes([d[0], d[1]]) == 0 || d[17] & 0xe0 != 0 {
        return None;
    }
    let width = u32::from(d[2]) | (u32::from(d[4] & 0xf0) << 4);
    let height = u32::from(d[5]) | (u32::from(d[7] & 0xf0) << 4);
    let hblank = u32::from(d[3]) | (u32::from(d[4] & 15) << 8);
    let vblank = u32::from(d[6]) | (u32::from(d[7] & 15) << 8);
    let hstart = u32::from(d[8]) | (u32::from(d[11] & 0xc0) << 2);
    let hpulse = u32::from(d[9]) | (u32::from(d[11] & 0x30) << 4);
    let vstart = u32::from(d[10] >> 4) | (u32::from(d[11] & 12) << 2);
    let vpulse = u32::from(d[10] & 15) | (u32::from(d[11] & 3) << 4);
    if width < 64 || height < 64 || hpulse == 0 || vpulse == 0
        || hstart + hpulse > hblank || vstart + vpulse > vblank
    {
        return None;
    }
    Some(Mode { width, height })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checksum(data: &mut [u8; 128]) {
        data[127] = data[..127].iter().fold(0u8, |n, &b| n.wrapping_sub(b));
    }

    #[test]
    fn preferred_requires_valid_base_and_progressive_pixel_timing() {
        let mut data = [0; 128];
        data[..8].copy_from_slice(&[0, 255, 255, 255, 255, 255, 255, 0]);
        data[18] = 1;
        data[19] = 4;
        data[24] = 2;
        data[54..72].copy_from_slice(&[
            2, 58, 128, 24, 113, 56, 45, 64, 88, 44, 69, 0, 0, 0, 0, 0, 0, 30,
        ]);
        checksum(&mut data);
        let mode = preferred(&data).unwrap();
        assert_eq!((mode.width, mode.height), (1920, 1080));
        assert!(preferred(&data[..127]).is_none());
        let mut corrupt = data;
        corrupt[28] ^= 1;
        assert!(preferred(&corrupt).is_none());
        for (byte, value) in [(0, 1), (18, 2), (24, 0), (71, 0x80), (63, 0), (60, 2)] {
            let mut invalid = data;
            invalid[byte] = value;
            checksum(&mut invalid);
            assert!(preferred(&invalid).is_none());
        }
    }
}
