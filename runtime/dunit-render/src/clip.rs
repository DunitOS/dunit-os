//! Group clipping: apply corner coverage once after all descendants paint.
use crate::{
    effects::{coverage, integer},
    PaintResult, Surface,
};
use alloc::{collections::TryReserveError, vec::Vec};
use dunit_ui::Rect;

/// Interpolate two completed pixels in premultiplied space, then return straight
/// ARGB. This also preserves color when one side has zero alpha.
fn mix(before: u32, after: u32, coverage: u32) -> u32 {
    if coverage == 0 {
        return before;
    }
    if coverage == 255 {
        return after;
    }
    let before_alpha = before >> 24;
    let after_alpha = after >> 24;
    if before_alpha == after_alpha {
        // With equal nonzero alpha it cancels from each unpremultiplication,
        // leaving ordinary RGB interpolation (including the opaque case).
        return if before_alpha == 0 {
            0
        } else {
            (before_alpha << 24) | crate::raster::lerp_color(before, after, coverage)
        };
    }
    let inv = 255 - coverage;
    let a = before_alpha * inv + after_alpha * coverage;
    if a == 0 {
        return 0;
    }
    let mut pixel = (a / 255) << 24;
    for shift in [0, 8, 16] {
        let channel = (((before >> shift) & 255) * before_alpha * inv
            + ((after >> shift) & 255) * after_alpha * coverage)
            / a;
        pixel |= channel << shift;
    }
    pixel
}
impl Surface<'_> {
    /// Draw a group inside a rectangular layout clip and apply rounded coverage
    /// to its completed pixels. Only corner pixels need a saved backdrop;
    /// overlapping children cannot accumulate the parent's edge coverage.
    pub fn with_rounded_clip(
        &mut self,
        rect: Rect,
        radius: f32,
        draw: impl FnOnce(&mut Self) -> PaintResult,
    ) -> PaintResult {
        let mut result = Ok(());
        self.with_clip(rect, |surface| {
            let geometry = integer(rect);
            let (x, y, w, h) = geometry;
            let radius = ((radius.max(0.) + 0.5) as i32).min(w.min(h).max(0) / 2);
            let (x0, y0, x1, y1) = surface.clip_rect(rect.x, rect.y, rect.w, rect.h);
            let save = || -> Result<Vec<(usize, u32, u32)>, TryReserveError> {
                let mut saved = Vec::new();
                if radius == 0 {
                    return Ok(saved);
                }
                let left_end = x1.min((x + radius).max(0) as usize);
                let right_start = x0.max((x + w - radius).max(0) as usize);
                let mut save_pixel = |px: usize, py: usize| -> Result<bool, TryReserveError> {
                    let cov = coverage(px as i32, py as i32, geometry, radius);
                    if cov == 255 {
                        return Ok(false);
                    }
                    saved.try_reserve(1)?;
                    let index = py * surface.stride + px;
                    saved.push((index, surface.pixels[index], cov));
                    Ok(true)
                };
                for py in y0..y1 {
                    if (y + radius..y + h - radius).contains(&(py as i32)) {
                        continue;
                    }
                    // Along a corner row, moving toward the shape center
                    // only decreases the sample distances from the arc center.
                    // Once a pixel is fully covered the rest of that half is.
                    for px in x0..left_end {
                        if !save_pixel(px, py)? {
                            break;
                        }
                    }
                    for px in (right_start..x1).rev() {
                        if !save_pixel(px, py)? {
                            break;
                        }
                    }
                }
                Ok(saved)
            };
            let saved = match save() {
                Ok(saved) => saved,
                Err(error) => {
                    result = Err(error);
                    return;
                }
            };
            result = draw(surface);
            for (index, before, cov) in saved {
                surface.pixels[index] = mix(before, surface.pixels[index], cov);
            }
        });
        result
    }
}

#[cfg(test)]
mod tests {
    use super::{coverage, integer, mix, Surface};
    use alloc::vec::Vec;
    use dunit_style::Color;
    use dunit_ui::Rect;

    fn scalar(before: u32, after: u32, coverage: u32) -> u32 {
        if coverage == 0 {
            return before;
        }
        if coverage == 255 {
            return after;
        }
        let wa = (before >> 24) * (255 - coverage);
        let wb = (after >> 24) * coverage;
        let alpha = wa + wb;
        if alpha == 0 {
            return 0;
        }
        let channel = |shift: u32| {
            (((before >> shift) & 255) * wa + ((after >> shift) & 255) * wb) / alpha
        };
        ((alpha / 255) << 24) | (channel(16) << 16) | (channel(8) << 8) | channel(0)
    }

    #[test]
    fn rounded_clip_mix_matches_premultiplied_reference_for_equal_and_different_alphas() {
        for alpha in 0u32..=255 {
            for coverage in 0u32..=255 {
                let rgb = alpha.wrapping_mul(0xda92_6bb3) ^ coverage.wrapping_mul(0x5d1b_82e7);
                let before = (alpha << 24) | (rgb & 0x00ff_ffff);
                for after_alpha in [0, alpha, (alpha + 1) & 255, 255] {
                    let after = (after_alpha << 24) | (rgb.rotate_left(13) & 0x00ff_ffff);
                    assert_eq!(mix(before, after, coverage), scalar(before, after, coverage));
                }
            }
        }
    }

    #[test]
    fn clipped_corner_scan_matches_per_pixel_coverage_across_nested_clips() {
        const WIDTH: usize = 41;
        const HEIGHT: usize = 37;
        const STRIDE: usize = 47;
        let color = Color::rgba(83, 171, 241, 97);
        let packed = crate::pack_argb(color);
        let before: Vec<_> = (0..(STRIDE * HEIGHT) as u32)
            .map(|n| n.wrapping_mul(0xda92_6bb3))
            .collect();

        let masks = [(-5, 2, 36, 34, 16), (4, -7, 42, 42, 21), (9, 10, 21, 19, 3)];
        let clips = [(0, 0, WIDTH, HEIGHT), (5, 1, 23, 24), (25, 16, 41, 37)];
        for (x, y, w, h, radius) in masks {
            let shape = Rect {
                x: x as f32,
                y: y as f32,
                w: w as f32,
                h: h as f32,
            };
            for (left, top, right, bottom) in clips {
                let clip = Rect {
                    x: left as f32,
                    y: top as f32,
                    w: (right - left) as f32,
                    h: (bottom - top) as f32,
                };
                let mut expected = before.clone();
                let mut actual = before.clone();
                let geometry = integer(shape);
                for py in top..bottom {
                    for px in left..right {
                        let cov = coverage(px as i32, py as i32, geometry, radius);
                        let index = py * STRIDE + px;
                        expected[index] = scalar(before[index], packed, cov);
                    }
                }
                let mut surface = Surface::new(&mut actual, WIDTH, HEIGHT);
                surface.stride = STRIDE;
                surface.with_clip(clip, |s| {
                    s.with_rounded_clip(shape, radius as f32, |s| {
                        s.clear(color);
                        Ok(())
                    })
                    .unwrap();
                });
                assert_eq!(actual, expected, "shape {geometry:?}, clip {clip:?}");
            }
        }
    }
}
