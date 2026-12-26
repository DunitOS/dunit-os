//! Early framebuffer drawing for the existing XRGB scanout contract.
//! No allocator or retained framebuffer pointer is required here.
use crate::display_geometry::Geometry;

#[repr(C)]
pub struct LimineFramebuffer {
    address: *mut u8,
    width: u64,
    height: u64,
    pitch: u64,
    bpp: u16,
    memory_model: u8,
    red_mask_size: u8,
    red_mask_shift: u8,
    green_mask_size: u8,
    green_mask_shift: u8,
    blue_mask_size: u8,
    blue_mask_shift: u8,
}

impl LimineFramebuffer {
    /// Accept exactly the pixel encoding used by terminal, compositor and
    /// backends. Limine RGB memory_model is 1; each channel occupies 8 bits.
    /// Do not reinterpret BGR, 16/24-bit or non-RGB memory as XRGB.
    pub(crate) fn geometry(&self) -> Option<Geometry> {
        if self.bpp != 32
            || self.memory_model != 1
            || (self.red_mask_size, self.red_mask_shift) != (8, 16)
            || (self.green_mask_size, self.green_mask_shift) != (8, 8)
            || (self.blue_mask_size, self.blue_mask_shift) != (8, 0)
        {
            return None;
        }
        Geometry::new(self.address as usize, self.width, self.height, self.pitch)
    }
}

const BOOT_BACKGROUND_BMP: &[u8] = include_bytes!("../../assets/gui/boot_blur.bmp");
const BOOT_BACKGROUND_WIDTH: usize = 1024;
const BOOT_BACKGROUND_HEIGHT: usize = 768;
const BOOT_BACKGROUND_OFFSET: usize = 54;
const BOOT_BACKGROUND_STRIDE: usize = BOOT_BACKGROUND_WIDTH * 3;

pub(crate) unsafe fn draw_boot_background(fb: Geometry) {
    let (width, height) = (fb.width() as usize, fb.height() as usize);
    if BOOT_BACKGROUND_BMP.len()
        < BOOT_BACKGROUND_OFFSET + BOOT_BACKGROUND_STRIDE * BOOT_BACKGROUND_HEIGHT
    {
        return;
    }

    for y in 0..height {
        let src_y = y.saturating_mul(BOOT_BACKGROUND_HEIGHT) / height.max(1);
        let bmp_y = BOOT_BACKGROUND_HEIGHT
            .saturating_sub(1)
            .saturating_sub(src_y.min(BOOT_BACKGROUND_HEIGHT - 1));
        for x in 0..width {
            let src_x = x.saturating_mul(BOOT_BACKGROUND_WIDTH) / width.max(1);
            let offset = BOOT_BACKGROUND_OFFSET
                + bmp_y * BOOT_BACKGROUND_STRIDE
                + src_x.min(BOOT_BACKGROUND_WIDTH - 1) * 3;
            if offset + 2 >= BOOT_BACKGROUND_BMP.len() {
                continue;
            }

            let b = BOOT_BACKGROUND_BMP[offset] as u32;
            let g = BOOT_BACKGROUND_BMP[offset + 1] as u32;
            let r = BOOT_BACKGROUND_BMP[offset + 2] as u32;
            let shade = 58;
            fb.write_pixel(
                x,
                y,
                ((r * shade / 100) << 16) | ((g * shade / 100) << 8) | (b * shade / 100),
            );
        }
    }
}

/// Shared 5x8 boot-console glyph table used by the early screen-log drawers.
/// One source of truth for `draw_text_direct` and `draw_colored_text`.
fn glyph_5x8(ch: u8) -> &'static [u8; 5] {
    match ch {
        b'A' => &[0x7C, 0x12, 0x11, 0x12, 0x7C],
        b'B' => &[0x7F, 0x49, 0x49, 0x49, 0x36],
        b'C' => &[0x3E, 0x41, 0x41, 0x41, 0x22],
        b'D' => &[0x7F, 0x41, 0x41, 0x22, 0x1C],
        b'E' => &[0x7F, 0x49, 0x49, 0x49, 0x41],
        b'F' => &[0x7F, 0x09, 0x09, 0x09, 0x01],
        b'G' => &[0x3E, 0x41, 0x49, 0x49, 0x7A],
        b'H' => &[0x7F, 0x08, 0x08, 0x08, 0x7F],
        b'I' => &[0x00, 0x41, 0x7F, 0x41, 0x00],
        b'K' => &[0x7F, 0x08, 0x14, 0x22, 0x41],
        b'L' => &[0x7F, 0x40, 0x40, 0x40, 0x40],
        b'M' => &[0x7F, 0x02, 0x0C, 0x02, 0x7F],
        b'N' => &[0x7F, 0x04, 0x08, 0x10, 0x7F],
        b'O' => &[0x3E, 0x41, 0x41, 0x41, 0x3E],
        b'P' => &[0x7F, 0x09, 0x09, 0x09, 0x06],
        b'R' => &[0x7F, 0x09, 0x19, 0x29, 0x46],
        b'S' => &[0x46, 0x49, 0x49, 0x49, 0x31],
        b'T' => &[0x01, 0x01, 0x7F, 0x01, 0x01],
        b'V' => &[0x1F, 0x20, 0x40, 0x20, 0x1F],
        b'W' => &[0x3F, 0x40, 0x38, 0x40, 0x3F],
        b'a' => &[0x20, 0x54, 0x54, 0x54, 0x78],
        b'b' => &[0x7F, 0x48, 0x44, 0x44, 0x38],
        b'c' => &[0x38, 0x44, 0x44, 0x44, 0x20],
        b'd' => &[0x38, 0x44, 0x44, 0x48, 0x7F],
        b'e' => &[0x38, 0x54, 0x54, 0x54, 0x18],
        b'f' => &[0x08, 0x7E, 0x09, 0x01, 0x02],
        b'g' => &[0x0C, 0x52, 0x52, 0x52, 0x3E],
        b'h' => &[0x7F, 0x08, 0x04, 0x04, 0x78],
        b'i' => &[0x00, 0x44, 0x7D, 0x40, 0x00],
        b'k' => &[0x7F, 0x10, 0x28, 0x44, 0x00],
        b'l' => &[0x00, 0x41, 0x7F, 0x40, 0x00],
        b'm' => &[0x7C, 0x04, 0x18, 0x04, 0x78],
        b'n' => &[0x7C, 0x08, 0x04, 0x04, 0x78],
        b'o' => &[0x38, 0x44, 0x44, 0x44, 0x38],
        b'p' => &[0x7C, 0x14, 0x14, 0x14, 0x08],
        b'r' => &[0x7C, 0x08, 0x04, 0x04, 0x08],
        b's' => &[0x48, 0x54, 0x54, 0x54, 0x20],
        b't' => &[0x04, 0x3F, 0x44, 0x40, 0x20],
        b'u' => &[0x3C, 0x40, 0x40, 0x20, 0x7C],
        b'v' => &[0x1C, 0x20, 0x40, 0x20, 0x1C],
        b'w' => &[0x3C, 0x40, 0x30, 0x40, 0x3C],
        b'y' => &[0x0C, 0x50, 0x50, 0x50, 0x3C],
        b'z' => &[0x44, 0x64, 0x54, 0x4C, 0x44],
        b'0' => &[0x3E, 0x51, 0x49, 0x45, 0x3E],
        b'1' => &[0x00, 0x42, 0x7F, 0x40, 0x00],
        b'2' => &[0x42, 0x61, 0x51, 0x49, 0x46],
        b'3' => &[0x21, 0x41, 0x45, 0x4B, 0x31],
        b'4' => &[0x18, 0x14, 0x12, 0x7F, 0x10],
        b'5' => &[0x27, 0x45, 0x45, 0x45, 0x39],
        b'6' => &[0x3C, 0x4A, 0x49, 0x49, 0x30],
        b'7' => &[0x01, 0x71, 0x09, 0x05, 0x03],
        b'8' => &[0x36, 0x49, 0x49, 0x49, 0x36],
        b'9' => &[0x06, 0x49, 0x49, 0x29, 0x1E],
        b' ' => &[0x00, 0x00, 0x00, 0x00, 0x00],
        b'-' => &[0x08, 0x08, 0x08, 0x08, 0x08],
        b'.' => &[0x00, 0x60, 0x60, 0x00, 0x00],
        b'[' => &[0x00, 0x7F, 0x41, 0x41, 0x00],
        b']' => &[0x00, 0x41, 0x41, 0x7F, 0x00],
        b':' => &[0x00, 0x36, 0x36, 0x00, 0x00],
        b'_' => &[0x40, 0x40, 0x40, 0x40, 0x40],
        b'/' => &[0x20, 0x10, 0x08, 0x04, 0x02],
        b'(' => &[0x00, 0x1C, 0x22, 0x41, 0x00],
        b')' => &[0x00, 0x41, 0x22, 0x1C, 0x00],
        b'x' => &[0x44, 0x28, 0x10, 0x28, 0x44],
        _ => &[0x00, 0x00, 0x00, 0x00, 0x00],
    }
}

/// Blit a single 5x8 glyph at pixel (x, y) in the given color. Shared blitter
/// for the boot-console text drawers.
unsafe fn blit_glyph_5x8(fb: Geometry, x: usize, y: usize, ch: u8, color: u32) {
    let glyph = glyph_5x8(ch);
    // Stop before addition: even arbitrary large coordinates cannot wrap.
    let width = (fb.width() as usize).saturating_sub(x).min(5);
    let height = (fb.height() as usize).saturating_sub(y).min(8);
    for dx in 0..width {
        let col = glyph[dx];
        for dy in 0..height {
            if (col >> dy) & 1 == 1 {
                fb.write_pixel(x + dx, y + dy, color);
            }
        }
    }
}

/// The caller owns the current writable framebuffer mapping. Stop at the
/// visible right edge rather than continuing to advance an unchecked offset.
pub(crate) unsafe fn draw_text_direct(fb: Geometry, x: usize, y: usize, text: &str, color: u32) {
    let mut current_x = x;
    for ch in text.bytes() {
        if current_x >= fb.width() as usize || y >= fb.height() as usize {
            break;
        }
        blit_glyph_5x8(fb, current_x, y, ch, color);
        current_x = current_x.saturating_add(6);
    }
}

pub(crate) unsafe fn draw_colored_text(fb: Geometry, x: usize, y: usize, text: &str) {
    let mut current_x = x;
    let mut in_bracket = false;
    let mut bracket_content = false;

    for ch in text.bytes() {
        if current_x >= fb.width() as usize || y >= fb.height() as usize {
            break;
        }
        if ch == b'[' {
            in_bracket = true;
            bracket_content = true;
        } else if ch == b']' {
            in_bracket = false;
        } else if ch == b' ' && bracket_content {
            bracket_content = false;
        }

        let color = if in_bracket || bracket_content || ch == b'[' || ch == b']' {
            0x00ff00
        } else {
            0xffffff
        };

        blit_glyph_5x8(fb, current_x, y, ch, color);
        current_x = current_x.saturating_add(6);
    }
}

pub(crate) unsafe fn draw_error_text(fb: Geometry, x: usize, y: usize, text: &str) {
    draw_text_direct(fb, x, y, text, 0xff0000);
}

#[cfg(test)]
mod tests {
    use super::*;

    const CANARY: u32 = 0x1345_6789;
    fn descriptor(address: *mut u32, width: u64, height: u64, pitch: u64) -> LimineFramebuffer {
        LimineFramebuffer {
            address: address.cast(),
            width,
            height,
            pitch,
            bpp: 32,
            memory_model: 1,
            red_mask_size: 8,
            red_mask_shift: 16,
            green_mask_size: 8,
            green_mask_shift: 8,
            blue_mask_size: 8,
            blue_mask_shift: 0,
        }
    }

    #[test]
    fn boot_format_rejects_non_xrgb_and_invalid_geometry_without_writes() {
        let mut pixels = [CANARY; 128];
        let ptr = pixels.as_mut_ptr();
        assert!(descriptor(ptr, 7, 5, 40).geometry().is_some());
        assert!(descriptor(core::ptr::null_mut(), 7, 5, 40)
            .geometry()
            .is_none());
        assert!(descriptor((ptr as usize + 1) as *mut u32, 7, 5, 40)
            .geometry()
            .is_none());
        for (w, h, pitch) in [
            (0, 5, 40),
            (7, 0, 40),
            (7, 5, 0),
            (7, 5, 24),
            (7, 5, 29),
            (u64::from(u32::MAX) + 1, 5, 40),
            (7, u64::from(u32::MAX) + 1, 40),
            (7, 5, u64::from(u32::MAX) + 1),
            (u32::MAX as u64, 1, 4),
            (1, u32::MAX as u64, (u32::MAX & !3) as u64),
        ] {
            assert!(descriptor(ptr, w, h, pitch).geometry().is_none());
        }
        assert!(descriptor((usize::MAX & !3) as *mut u32, 7, 5, 40)
            .geometry()
            .is_none());
        #[cfg(target_arch = "x86_64")]
        {
            assert!(descriptor(0x0000_8000_0000_0000usize as *mut u32, 1, 1, 4)
                .geometry()
                .is_none());
            assert!(descriptor(0x0000_7fff_ffff_fffcusize as *mut u32, 1, 2, 4)
                .geometry()
                .is_none());
        }
        let mut fb = descriptor(ptr, 7, 5, 40);
        for bpp in [0, 8, 16, 24, 30, 48, 64] {
            fb.bpp = bpp;
            assert!(fb.geometry().is_none());
        }
        fb.bpp = 32;
        fb.memory_model = 0;
        assert!(fb.geometry().is_none());
        fb.memory_model = 1;
        fb.red_mask_size = 5;
        assert!(fb.geometry().is_none());
        fb.red_mask_size = 8;
        fb.red_mask_shift = 0;
        assert!(fb.geometry().is_none());
        fb.red_mask_shift = 16;
        fb.green_mask_size = 10;
        assert!(fb.geometry().is_none());
        fb.green_mask_size = 8;
        fb.green_mask_shift = 0;
        assert!(fb.geometry().is_none());
        fb.green_mask_shift = 8;
        fb.blue_mask_size = 6;
        assert!(fb.geometry().is_none());
        fb.blue_mask_size = 8;
        fb.blue_mask_shift = 16;
        assert!(fb.geometry().is_none());
        assert!(pixels.iter().all(|&pixel| pixel == CANARY));
    }

    #[test]
    fn boot_background_writes_visible_pixels_only_with_padded_stride() {
        // Prefix, trailing sentinel, and every row's padding are protected.
        let mut pixels = [CANARY; 8 + 5 * 10 + 8];
        let fb = descriptor(unsafe { pixels.as_mut_ptr().add(8) }, 7, 5, 40)
            .geometry()
            .unwrap();
        assert_eq!(fb.byte_len(), 200);
        unsafe {
            draw_boot_background(fb);
        }
        assert!(pixels[..8].iter().all(|&p| p == CANARY));
        for row in pixels[8..58].chunks_exact(10) {
            assert!(row[..7].iter().all(|&p| p != CANARY));
            assert_eq!(row[7..], [CANARY; 3]);
        }
        assert!(pixels[58..].iter().all(|&p| p == CANARY));
    }

    #[test]
    fn boot_glyphs_clip_both_axes_and_huge_coordinates() {
        let mut pixels = [CANARY; 5 + 3 * 6 + 5];
        let fb = descriptor(unsafe { pixels.as_mut_ptr().add(5) }, 3, 3, 24)
            .geometry()
            .unwrap();
        unsafe {
            // B's first glyph column is 0x7f. Only its last visible column
            // and two visible rows may change. The rest of the text is clipped.
            draw_text_direct(fb, 2, 1, "BBBBBBBB", 0x00ff00);
            draw_colored_text(fb, 10, 0, "[OK] test");
            draw_error_text(fb, 0, 700, "FAIL");
            draw_text_direct(fb, usize::MAX, usize::MAX, "B", 0xffffff);
            draw_colored_text(fb, 0, usize::MAX, "test");
        }
        let mut expected = [CANARY; 5 + 3 * 6 + 5];
        expected[5 + 6 + 2] = 0x00ff00;
        expected[5 + 12 + 2] = 0x00ff00;
        assert_eq!(pixels, expected);
        unsafe {
            draw_error_text(fb, 2, 2, "B");
        }
        expected[5 + 12 + 2] = 0xff0000;
        assert_eq!(pixels, expected);
    }

    #[test]
    fn one_pixel_boot_mode_stays_in_its_extent() {
        let mut pixels = [CANARY; 5];
        let fb = descriptor(unsafe { pixels.as_mut_ptr().add(1) }, 1, 1, 8)
            .geometry()
            .unwrap();
        unsafe {
            draw_boot_background(fb);
            draw_text_direct(fb, 0, 0, "B", 0x123456);
        }
        assert_eq!(pixels, [CANARY, 0x123456, CANARY, CANARY, CANARY]);
    }
}
