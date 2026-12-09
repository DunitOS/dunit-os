//! Integer raster kernels shared by SDK surfaces and desktop decorations.
/// Linear RGB interpolation between `a` and `b`; `t` in 0..=255 (0 = a, 255 = b).
#[inline]
pub fn lerp_color(a: u32, b: u32, t: u32) -> u32 {
    let t = t.min(255);
    let inv = 255 - t;
    let r = (((a >> 16) & 0xFF) * inv + ((b >> 16) & 0xFF) * t) / 255;
    let g = (((a >> 8) & 0xFF) * inv + ((b >> 8) & 0xFF) * t) / 255;
    let bl = ((a & 0xFF) * inv + (b & 0xFF) * t) / 255;
    (r << 16) | (g << 8) | bl
}

// Rounded-corner selection bitmask for `fill_rrect*` (which corners get the arc).
pub const RR_TL: u8 = 1;
pub const RR_TR: u8 = 2;
pub const RR_BL: u8 = 4;
pub const RR_BR: u8 = 8;
pub const RR_ALL: u8 = RR_TL | RR_TR | RR_BL | RR_BR;
pub const RR_TOP: u8 = RR_TL | RR_TR;

/// Coverage 0..255 of pixel (px,py) inside rounded-rect [x,y,w,h] radius `r`.
/// Straight edges and non-selected corners return 255; a selected corner is
/// 4x4-supersampled in 1/8-px units for a cheap anti-aliased arc (integer only).
pub fn rr_cov(px: i32, py: i32, x: i32, y: i32, w: i32, h: i32, r: i32, corners: u8) -> u32 {
    if r <= 0 {
        return 255;
    }
    let (cx, cy, bit);
    if px < x + r && py < y + r {
        cx = x + r;
        cy = y + r;
        bit = RR_TL;
    } else if px >= x + w - r && py < y + r {
        cx = x + w - r;
        cy = y + r;
        bit = RR_TR;
    } else if px < x + r && py >= y + h - r {
        cx = x + r;
        cy = y + h - r;
        bit = RR_BL;
    } else if px >= x + w - r && py >= y + h - r {
        cx = x + w - r;
        cy = y + h - r;
        bit = RR_BR;
    } else {
        return 255;
    }
    if corners & bit == 0 {
        return 255;
    }
    let r8 = (r * 8) as i64;
    let r2 = r8 * r8;
    // The samples in a corner pixel all lie on the same side of each axis.
    // Reflect into one quadrant and test the extreme sample distances first.
    let dx = ((i64::from(px) - i64::from(cx)) * 8 + 4).abs();
    let dy = ((i64::from(py) - i64::from(cy)) * 8 + 4).abs();
    let near_x = dx - 3;
    let near_y = dy - 3;
    let nearest = near_x * near_x + near_y * near_y;
    if nearest > r2 {
        return 0;
    }
    // For each axis, (d + 3)^2 - (d - 3)^2 = 12*d.
    if nearest + 12 * (dx + dy) <= r2 {
        return 255;
    }

    let mut inside = 0u32;
    for sample_y in [dy - 3, dy - 1, dy + 1, dy + 3] {
        let y2 = sample_y * sample_y;
        for sample_x in [dx - 3, dx - 1, dx + 1, dx + 3] {
            inside += u32::from(sample_x * sample_x + y2 <= r2);
        }
    }
    inside * 255 / 16
}
