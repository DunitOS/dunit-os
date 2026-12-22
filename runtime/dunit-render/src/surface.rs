//! The ARGB8888 pixel surface and its drawing primitives.

use alloc::sync::Arc;
use core::ops::Deref;
use dunit_style::value::Color;
use dunit_text::{Font, GlyphBitmap, GlyphCache, GlyphId};
use dunit_ui::Rect;

/// Pack an DSS [`Color`] into a `0xAARRGGBB` pixel.
pub fn pack_argb(c: Color) -> u32 {
    ((c.a as u32) << 24) | ((c.r as u32) << 16) | ((c.g as u32) << 8) | (c.b as u32)
}

pub(crate) enum PaintGlyph {
    Owned(GlyphBitmap),
    Shared(Arc<GlyphBitmap>),
}
impl Deref for PaintGlyph {
    type Target = GlyphBitmap;
    fn deref(&self) -> &GlyphBitmap {
        match self {
            Self::Owned(bitmap) => bitmap,
            Self::Shared(bitmap) => bitmap,
        }
    }
}
/// A mutable ARGB8888 pixel buffer. Pixels are `0xAARRGGBB`; `stride` is the
/// number of pixels per row (`>= width`), so a surface can address a sub-window
/// of a larger buffer.
pub struct Surface<'a> {
    pub pixels: &'a mut [u32],
    pub width: usize,
    pub height: usize,
    pub stride: usize,
    clip: (usize, usize, usize, usize),
    glyph_cache: Option<&'a mut GlyphCache>,
}

impl<'a> Surface<'a> {
    /// A surface over a tightly packed `width * height` buffer (stride = width).
    pub fn new(pixels: &'a mut [u32], width: usize, height: usize) -> Surface<'a> {
        Surface {
            pixels,
            width,
            height,
            stride: width,
            clip: (0, 0, width, height),
            glyph_cache: None,
        }
    }

    /// A surface using a renderer-owned mask cache. Colors/positions remain
    /// paint-time data; the cache stores coverage only.
    pub fn with_glyph_cache(
        pixels: &'a mut [u32],
        width: usize,
        height: usize,
        cache: &'a mut GlyphCache,
    ) -> Self {
        Self {
            glyph_cache: Some(cache),
            ..Self::new(pixels, width, height)
        }
    }
    pub(crate) fn rasterize(&mut self, font: &Font, glyph: GlyphId, px: f32) -> Option<PaintGlyph> {
        match self.glyph_cache.as_deref_mut() {
            Some(cache) => cache.rasterize(font, glyph, px).map(PaintGlyph::Shared),
            None => font.rasterize(glyph, px).map(PaintGlyph::Owned),
        }
    }

    /// Intersect a temporary clip with the current one. Drawing coordinates
    /// stay in surface space; nested clips cannot escape their parent. Empty
    /// intersections skip the callback (and expensive glyph rasterization).
    pub fn with_clip(&mut self, rect: Rect, draw: impl FnOnce(&mut Self)) {
        let previous = self.clip;
        self.clip = self.clip_rect(rect.x, rect.y, rect.w.max(0.0), rect.h.max(0.0));
        if self.clip.0 < self.clip.2 && self.clip.1 < self.clip.3 {
            draw(self);
        }
        self.clip = previous;
    }

    pub(crate) fn clip_bounds(&self) -> (usize, usize, usize, usize) {
        self.clip
    }

    /// The pixel at `(x, y)`, or 0 if out of bounds (test/debug helper).
    pub fn get(&self, x: usize, y: usize) -> u32 {
        if x < self.width && y < self.height {
            self.pixels[y * self.stride + x]
        } else {
            0
        }
    }

    /// Alpha-blend `color` over the pixel at `(x, y)` (src-over). Out-of-bounds
    /// and fully transparent writes are no-ops.
    pub(crate) fn blend(&mut self, x: usize, y: usize, color: Color, cov: u8) {
        if x < self.clip.0 || y < self.clip.1 || x >= self.clip.2 || y >= self.clip.3 {
            return;
        }
        let a = (color.a as u32 * cov as u32) / 255;
        if a != 0 {
            blend_pixel(&mut self.pixels[y * self.stride + x], color, a);
        }
    }

    /// Composite a complete, tightly packed premultiplied ARGB layer through this surface's
    /// existing clip and alpha kernels. Invalid dimensions are rejected.
    pub fn blit_premultiplied(&mut self, pixels: &[u32], width: usize, height: usize) -> bool {
        if width.checked_mul(height) != Some(pixels.len()) {
            return false;
        }
        let (x0, y0, x1, y1) = self.clip;
        let x1 = x1.min(width);
        if x0 >= x1 {
            return true;
        }
        for y in y0..y1.min(height) {
            let from = y * width;
            let to = y * self.stride;
            let src = &pixels[from + x0..from + x1];
            let dst = &mut self.pixels[to + x0..to + x1];
            for (dst, &src) in dst.iter_mut().zip(src) {
                let alpha = src >> 24;
                if alpha == 255 {
                    *dst = src;
                } else if alpha != 0 {
                    *dst = blend_premultiplied_pixel(*dst, src, 255 - alpha);
                }
            }
        }
        true
    }

    /// Overwrite every pixel in the current clip with `color` (a straight store,
    /// NOT a blend). Without a clip this resets the entire surface. Use
    /// this — never `fill_rect` — for a per-frame background reset when the
    /// surface is presented as translucent ARGB: `fill_rect` composites src-over
    /// onto whatever the buffer held last frame, so a `bg_alpha < 255` fill would
    /// accumulate alpha over the previous frame's already-blended contents and
    /// drift toward opaque. `clear` writes the exact `0xAARRGGBB` the client wants
    /// the compositor to see, so the desktop shows through with a stable alpha.
    pub fn clear(&mut self, color: Color) {
        let packed = pack_argb(color);
        for py in self.clip.1..self.clip.3 {
            let row = py * self.stride;
            self.pixels[row + self.clip.0..row + self.clip.2].fill(packed);
        }
    }

    /// Fill the rect `(x, y, w, h)` (surface pixels, clipped) with `color`,
    /// alpha-blended. Fractional coordinates are rounded to the nearest pixel.
    pub fn fill_rect(&mut self, x: f32, y: f32, w: f32, h: f32, color: Color) {
        if color.a == 0 || w <= 0.0 || h <= 0.0 {
            return;
        }
        let (x0, y0, x1, y1) = self.clip_rect(x, y, w, h);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        for py in y0..y1 {
            let row = py * self.stride;
            let pixels = &mut self.pixels[row + x0..row + x1];
            if color.a == 255 {
                pixels.fill(pack_argb(color));
            } else {
                for pixel in pixels {
                    blend_pixel(pixel, color, u32::from(color.a));
                }
            }
        }
    }

    /// Stroke a `width`-thick border just inside the rect `(x, y, w, h)`, so the
    /// border stays within the node's box (border-box semantics).
    pub fn stroke_rect(&mut self, x: f32, y: f32, w: f32, h: f32, width: f32, color: Color) {
        if color.a == 0 || width <= 0.0 || w <= 0.0 || h <= 0.0 {
            return;
        }
        // Clamp thickness so opposite edges never overlap past the box centre.
        let t = fmin(width, fmin(w, h) / 2.0);
        self.fill_rect(x, y, w, t, color); // top
        self.fill_rect(x, y + h - t, w, t, color); // bottom
        self.fill_rect(x, y, t, h, color); // left
        self.fill_rect(x + w - t, y, t, h, color); // right
    }

    /// Blit a glyph coverage mask in `color`, with the mask's top-left at pixel
    /// `(ox, oy)`. Coverage scales the color's alpha per pixel (anti-aliasing).
    pub fn blit_glyph(&mut self, glyph: &GlyphBitmap, ox: i32, oy: i32, color: Color) {
        if color.a == 0 || glyph.width == 0 || glyph.height == 0
            || glyph.coverage.len() < glyph.width.saturating_mul(glyph.height)
        {
            return;
        }
        let (ox, oy) = (i64::from(ox), i64::from(oy));
        let (left, top, right, bottom) = self.clip;
        let x0 = ox.max(left as i64);
        let x1 = ox.saturating_add(glyph.width as i64).min(right as i64);
        let y0 = oy.max(top as i64);
        let y1 = oy.saturating_add(glyph.height as i64).min(bottom as i64);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let width = (x1 - x0) as usize;
        let source_x = (x0 - ox) as usize;
        for py in y0..y1 {
            let dest = py as usize * self.stride + x0 as usize;
            let source = (py - oy) as usize * glyph.width + source_x;
            let pixels = &mut self.pixels[dest..dest + width];
            let coverage = &glyph.coverage[source..source + width];
            for (pixel, &cov) in pixels.iter_mut().zip(coverage) {
                let a = (u32::from(color.a) * u32::from(cov)) / 255;
                if a != 0 {
                    blend_pixel(pixel, color, a);
                }
            }
        }
    }

    /// Blit a straight-alpha RGBA image over the surface, its top-left at pixel
    /// `(ox, oy)`, alpha-blended (src-over) per pixel. The raw `.rgba` asset is
    /// tightly packed in `R, G, B, A` order. A short slice still draws the complete
    /// pixels in its prefix, including those in a final partial row.
    pub fn blit_image(&mut self, ox: i32, oy: i32, rgba: &[u8], w: usize, h: usize) {
        let available = rgba.len() / 4;
        if w == 0 || h == 0 || available == 0 {
            return;
        }

        let (left, top, right, bottom) = self.clip;
        let (dst_x, src_x, columns) = image_span(ox, w, left, right.min(self.width));
        let (dst_y, src_y, rows) = image_span(oy, h, top, bottom.min(self.height));
        if columns == 0 || rows == 0 {
            return;
        }

        // Skip the length division for ordinary, fully backed visible rows.
        // On a truncated image, bound the loop by its complete-pixel prefix.
        let rows = if (src_y + rows).checked_mul(w).is_some_and(|end| end <= available) {
            rows
        } else {
            rows.min(available.div_ceil(w).saturating_sub(src_y))
        };
        for row in 0..rows {
            // src_y + row < ceil(available / w), so source_row is < available.
            let source_row = (src_y + row) * w;
            let source_columns = (available - source_row).min(w);
            let count = columns.min(source_columns.saturating_sub(src_x));
            if count == 0 {
                continue;
            }

            // The surface's public dimensions/stride need not describe the
            // entire destination slice. Never wrap the backing-store offset.
            let Some(offset) = (dst_y + row)
                .checked_mul(self.stride)
                .and_then(|offset| offset.checked_add(dst_x))
            else {
                return;
            };
            let Some(dest) = self.pixels.get_mut(offset..) else {
                return;
            };
            let count = count.min(dest.len());
            let source = (source_row + src_x) * 4;
            let rgba = &rgba[source..source + count * 4];
            for (pixel, rgba) in dest[..count].iter_mut().zip(rgba.chunks_exact(4)) {
                let a = rgba[3];
                if a != 0 {
                    blend_pixel(pixel, Color::rgba(rgba[0], rgba[1], rgba[2], a), u32::from(a));
                }
            }
        }
    }

    /// Round `(x, y, w, h)` to integer pixels and clip to the surface.
    pub(crate) fn clip_rect(&self, x: f32, y: f32, w: f32, h: f32) -> (usize, usize, usize, usize) {
        let x0 = clamp_usize(round_i32(x), self.width).max(self.clip.0);
        let y0 = clamp_usize(round_i32(y), self.height).max(self.clip.1);
        let x1 = clamp_usize(round_i32(x + w), self.width).min(self.clip.2);
        let y1 = clamp_usize(round_i32(y + h), self.height).min(self.clip.3);
        (x0, y0, x1, y1)
    }
}

/// Return the destination start, source start, and span length for one image
/// axis. Keep the signed origin out of row/column index arithmetic.
#[inline]
fn image_span(origin: i32, extent: usize, clip_start: usize, clip_end: usize) -> (usize, usize, usize) {
    let dst_origin = origin.max(0) as usize;
    let src_origin = origin.min(0).unsigned_abs() as usize;
    let dst = dst_origin.max(clip_start);
    let src = src_origin.saturating_add(dst - dst_origin);
    let count = extent.saturating_sub(src).min(clip_end.saturating_sub(dst));
    (dst, src, count)
}

/// Blend the red/blue and alpha/green pairs in independent 16-bit lanes.
#[inline]
fn blend_premultiplied_pixel(dst: u32, src: u32, inv: u32) -> u32 {
    const LANES: u32 = 0x00ff_00ff;
    fn pair(dst: u32, src: u32, inv: u32) -> u32 {
        let product = (dst & LANES) * inv;
        // Exact floor(p / 255) = (p + 1 + (p >> 8)) >> 8 for p <= 255².
        // Each lane's largest biased numerator is 65,280, so no lane carries.
        let sum = ((product + 0x0001_0001 + ((product >> 8) & LANES)) >> 8) & LANES;
        let sum = sum + (src & LANES);
        // Each lane is in 0..=510. Its ninth bit selects saturation to 255.
        let saturated = ((sum & 0x0100_0100) >> 8) * 255;
        (sum | saturated) & LANES
    }
    pair(dst, src, inv) | (pair(dst >> 8, src >> 8, inv) << 8)
}

#[inline]
fn blend_pixel(pixel: &mut u32, color: Color, a: u32) {
    if a == 255 {
        *pixel = pack_argb(color);
        return;
    }
    let dst = *pixel;
    let inv = 255 - a;
    let r = (u32::from(color.r) * a + ((dst >> 16) & 0xff) * inv) / 255;
    let g = (u32::from(color.g) * a + ((dst >> 8) & 0xff) * inv) / 255;
    let b = (u32::from(color.b) * a + (dst & 0xff) * inv) / 255;
    let out_a = a + (dst >> 24) * inv / 255;
    *pixel = (out_a << 24) | (r << 16) | (g << 8) | b;
}

/// Round to nearest, ties toward +infinity; clamps below at 0.
fn round_i32(v: f32) -> i32 {
    if v <= 0.0 {
        0
    } else {
        (v + 0.5) as i32
    }
}

fn clamp_usize(v: i32, max: usize) -> usize {
    if v < 0 {
        0
    } else if v as usize > max {
        max
    } else {
        v as usize
    }
}

fn fmin(a: f32, b: f32) -> f32 {
    if a < b {
        a
    } else {
        b
    }
}

#[cfg(test)]
mod image_tests {
    use super::*;

    const W: usize = 9;
    const H: usize = 7;
    const STRIDE: usize = 13;
    const LEN: usize = STRIDE * H + 3;
    const OUTER: Rect = Rect { x: 1.0, y: 1.0, w: 7.0, h: 5.0 };
    const INNER: Rect = Rect { x: 3.25, y: 0.75, w: 5.5, h: 3.75 };
    const EMPTY: Rect = Rect { x: 8.0, y: 0.0, w: 1.0, h: 6.0 };

    // Old scalar traversal, on the bounded non-overflowing domain where all
    // of its original signed and usize arithmetic is defined.
    fn scalar(s: &mut Surface<'_>, ox: i32, oy: i32, rgba: &[u8], w: usize, h: usize) {
        for iy in 0..h {
            let py = oy + iy as i32;
            for ix in 0..w {
                let o = (iy * w + ix) * 4;
                if o + 4 > rgba.len() {
                    return; // ran off the end of the data: nothing more to draw.
                }
                let px = ox + ix as i32;
                if px < 0 || py < 0 || px as usize >= s.width || py as usize >= s.height {
                    continue;
                }
                let a = rgba[o + 3];
                if a == 0 {
                    continue;
                }
                let color = Color::rgba(rgba[o], rgba[o + 1], rgba[o + 2], a);
                s.blend(px as usize, py as usize, color, 255);
            }
        }
    }

    fn initial() -> [u32; LEN] {
        core::array::from_fn(|i| (i as u32).wrapping_mul(0x9e37_79b9) ^ 0x7d32_5487)
    }

    fn source() -> [u8; 16 * 9 * 4 + 8] {
        core::array::from_fn(|i| {
            if i % 4 == 3 {
                [0, 1, 63, 128, 254, 255][(i / 4) % 6]
            } else {
                (i as u8).wrapping_mul(73)
            }
        })
    }

    #[test]
    fn rgba_spans_match_old_scalar_on_the_whole_strided_buffer() {
        let rgba = source();
        for (w, h) in [(0usize, 5usize), (6, 0), (1, 1), (3, 2), (4, 5), (16, 9)] {
            let row = w * 4;
            let total = row * h;
            for len in [
                0, 1, 3, 4, 5, row.saturating_sub(1), row, row + 1, row + 3, row + 4,
                total.saturating_sub(3), total.saturating_sub(1), total, total + 5,
            ] {
                for (ox, oy) in [
                    (-19, 1), (-3, -2), (-2, 1), (0, 0), (2, -3), (3, 2),
                    (6, 4), (8, 6), (9, 2), (1, 7), (14, 12),
                ] {
                    for mode in 0..4 {
                        let mut actual = initial();
                        let mut expected = actual;
                        for (pixels, reference) in [(&mut actual, false), (&mut expected, true)] {
                            let mut s = Surface::new(pixels, W, H);
                            s.stride = STRIDE;
                            let draw = |s: &mut Surface<'_>| {
                                if reference {
                                    scalar(s, ox, oy, &rgba[..len], w, h);
                                } else {
                                    s.blit_image(ox, oy, &rgba[..len], w, h);
                                }
                            };
                            match mode {
                                0 => draw(&mut s),
                                1 => s.with_clip(OUTER, draw),
                                2 => s.with_clip(OUTER, |s| s.with_clip(INNER, draw)),
                                _ => s.with_clip(OUTER, |s| {
                                    s.with_clip(EMPTY, |_| panic!("empty nested clip called"));
                                    s.with_clip(INNER, draw);
                                }),
                            }
                        }
                        assert_eq!(actual, expected, "size {w}x{h}, len {len}, at {ox},{oy}, clip {mode}");
                    }
                }
            }
        }
    }

    #[test]
    fn rgba_spans_do_not_wrap_extreme_origins_or_dimensions() {
        let rgba = &source()[..31];
        for (ox, oy, w, h) in [
            (i32::MIN, 1, usize::MAX, usize::MAX),
            (i32::MAX, 1, 3, 2),
            (1, i32::MIN, 1, usize::MAX),
            (1, i32::MAX, 1, usize::MAX),
            (-2, 1, usize::MAX, usize::MAX),
            (-1, 0, 3, usize::MAX),
            (0, 0, 0, usize::MAX),
        ] {
            let mut actual = initial();
            let mut expected = actual;
            let mut a = Surface::new(&mut actual, W, H);
            let mut e = Surface::new(&mut expected, W, H);
            a.stride = STRIDE;
            e.stride = STRIDE;
            a.blit_image(ox, oy, rgba, w, h);

            // A mathematical per-pixel reference for the domain the old
            // implementation could panic or wrap in. It never uses w*h.
            if w != 0 {
                for (i, p) in rgba.chunks_exact(4).enumerate() {
                    let row = i / w;
                    if row >= h {
                        break;
                    }
                    let x = i128::from(ox) + (i % w) as i128;
                    let y = i128::from(oy) + row as i128;
                    if (0..W as i128).contains(&x) && (0..H as i128).contains(&y) {
                        e.blend(x as usize, y as usize, Color::rgba(p[0], p[1], p[2], p[3]), 255);
                    }
                }
            }
            assert_eq!(actual, expected, "extreme at {ox},{oy}, size {w}x{h}");
        }
    }

    #[test]
    fn rgba_spans_do_not_wrap_destination_stride() {
        let mut pixels = initial();
        let before = pixels;
        let mut s = Surface::new(&mut pixels, W, H);
        s.stride = usize::MAX;
        s.blit_image(1, 2, &[1, 2, 3, 255], 1, 1);
        assert_eq!(pixels, before);
    }
}
