//! Shared decoration and client-surface painter used for live windows and isolated animation snapshots.
use super::*;

#[derive(Default)]
pub struct BlurCache {
    sig: u64,
    rect: (usize, usize, usize, usize),
    pixels: Vec<u32>,
    valid: bool,
}

impl BlurCache {
    pub fn matches(&self, sig: u64, rect: (usize, usize, usize, usize)) -> bool {
        self.valid
            && self.sig == sig
            && self.rect == rect
            && rect.2 > 0
            && rect.3 > 0
            && self.pixels.len() >= rect.2 * rect.3
    }
}

pub fn paint(
    back: &mut [u32],
    bw: usize,
    bh: usize,
    w: &Win,
    is_focused: bool,
    a: i32,
    theme: &Theme,
    ly: &Layout,
    skin: &dunit_style::shell::Visuals,
    fx: &Effects,
    font: Option<&Font>,
    apps: &Applications,
    mx: i32,
    my: i32,
    win_backing: &mut Vec<u32>,
    argb_blit_logged: &mut bool,
    blur_a: &mut Vec<u32>,
    blur_b: &mut Vec<u32>,
) {
    paint_with_blur_cache(
        back,
        bw,
        bh,
        w,
        is_focused,
        a,
        theme,
        ly,
        skin,
        fx,
        font,
        apps,
        mx,
        my,
        win_backing,
        argb_blit_logged,
        blur_a,
        blur_b,
        None,
    );
}

pub fn paint_with_blur_cache(
    back: &mut [u32],
    bw: usize,
    bh: usize,
    w: &Win,
    is_focused: bool,
    a: i32,
    theme: &Theme,
    ly: &Layout,
    skin: &dunit_style::shell::Visuals,
    fx: &Effects,
    font: Option<&Font>,
    apps: &Applications,
    mx: i32,
    my: i32,
    _win_backing: &mut Vec<u32>,
    argb_blit_logged: &mut bool,
    blur_a: &mut Vec<u32>,
    blur_b: &mut Vec<u32>,
    blur_cache: Option<(&mut BlurCache, u64)>,
) {
    let (ox, oy, ow, oh) = w.outer();
    let bcol = if is_focused {
        theme.border_focused
    } else {
        theme.border_unfocused
    };
    let tcol = if is_focused {
        theme.title_focused
    } else {
        theme.title_unfocused
    };
    if fx.shadow > 0 {
        draw_soft_shadow(skin,
            back,
            bw,
            bh,
            ox,
            oy,
            ow,
            oh,
            fx.corner_radius,
            fx.shadow,
            fx.shadow_alpha * a / 255,
        );
    }
    // Rounded frame: top corners only, so the square-bottomed client
    // surface tucks flush against the bottom edge (no corner poke-through).
    // Skip the content rectangle so we neither waste work under opaque clients
    // nor clobber the background under translucent ARGB clients.
    let want = (w.surface_w as usize).saturating_mul(w.surface_h as usize);
    let has_content = !w.buf_ptr.is_null() && want > 0 && want * 4 <= w.buf_size;
    let cutout = has_content.then_some((w.cx, w.cy, w.sw, w.sh));
    fill_rrect_grad_cutout(
        back,
        bw,
        bh,
        ox,
        oy,
        ow,
        oh,
        fx.corner_radius,
        RR_TOP,
        shade(bcol, skin.border_gradient_top),
        shade(bcol, skin.border_gradient_bottom),
        a,
        cutout,
    );
    fill_rrect_grad(
        back,
        bw,
        bh,
        w.cx,
        w.cy - w.title_h,
        w.sw,
        w.title_h,
        fx.corner_radius,
        RR_TOP,
        shade(tcol, skin.title_gradient_top),
        shade(tcol, skin.title_gradient_bottom),
        a,
    );
    for (role, color) in [(0, theme.close), (1, theme.minimize), (2, theme.maximize)] {
        let (x, y, size, _) = w.control_rect(role, skin);
        let radius = if w.traffic_lights {
            size / 2
        } else {
            fx.corner_radius.min(size / 2)
        };
        fill_rrect(
            back,
            bw,
            bh,
            x,
            y,
            size,
            size,
            radius,
            RR_ALL,
            ((a as u32) << 24) | (color & 0x00FF_FFFF),
        );
        // Traffic lights reveal action glyphs on hover, like desktop controls.
        if !w.traffic_lights || in_rect(w.control_rect(role, skin), mx, my) {
            let glyph = if is_focused {
                theme.title_text_focused
            } else {
                theme.title_text_unfocused
            };
            let col = ((a as u32) << 24) | (glyph & 0x00FF_FFFF);
            let half = (size / 2).max(skin.control_glyph_min).min(size);
            let gx = x + (size - half) / 2;
            let gy = y + size / 2;
            if role == 1 {
                fill_rect_alpha(back, bw, bh, gx, gy, half, skin.control_glyph_stroke, col);
            }
            if role == 2 {
                let top = y + (size - half) / 2;
                fill_rect_alpha(back, bw, bh, gx, top, half, skin.control_glyph_stroke, col);
                fill_rect_alpha(back, bw, bh, gx, top + half - skin.control_glyph_stroke, half, skin.control_glyph_stroke, col);
                fill_rect_alpha(back, bw, bh, gx, top, skin.control_glyph_stroke, half, col);
                fill_rect_alpha(back, bw, bh, gx + half - skin.control_glyph_stroke, top, skin.control_glyph_stroke, half, col);
            }
            if role == 0 && w.traffic_lights {
                for j in 0..half {
                    fill_rect_alpha(back, bw, bh, gx + j, y + (size - half) / 2 + j, 1, 1, col);
                    fill_rect_alpha(
                        back,
                        bw,
                        bh,
                        gx + half - 1 - j,
                        y + (size - half) / 2 + j,
                        1,
                        1,
                        col,
                    );
                }
            }
        }
    }
    // Keep the title clear of controls, including on a narrow window.
    if a > 0 {
        if let Some(f) = font {
            let px = ly.title_font_px as f32;
            let baseline = w.cy - w.title_h / 2 + skin.title_baseline_offset;
            let txtcol = if is_focused {
                theme.title_text_focused & 0x00FF_FFFF
            } else {
                theme.title_text_unfocused & 0x00FF_FFFF
            };
            let title = win_title(&apps, w.app);
            let clip = skin.title_rect((w.cx, w.cy, w.sw, w.sh), w.title_h, w.traffic_lights);
            let tx = if w.traffic_lights {
                (w.cx + (w.sw - text_width_ttf(f, title, px)) / 2).max(clip.0)
            } else {
                clip.0
            };
            draw_text_ttf_alpha_clipped(back, bw, bh, f, tx, baseline, px, title, txtcol, a as u32, clip);
        }
    }
    // Client surface. Held back until the frame is nearly solid so the
    // grow-in shows a clean card, not a half-blended image. XRGB surfaces
    // are an opaque copy (fast path); ARGB surfaces blend per-pixel over
    // the restored backing so a translucent client reveals the desktop.
    if a > 0 {
        let want = (w.surface_w as usize) * (w.surface_h as usize);
        if !w.buf_ptr.is_null() && want > 0 && want * 4 <= w.buf_size {
            if w.format == FORMAT_ARGB8888 && fx.blur && fx.blur_radius > 0 {
                let (x0, y0, cw, ch) = clip_to_screen(w.cx, w.cy, w.sw, w.sh, bw, bh);
                let mut used_cache = false;
                if let Some((ref cache, sig)) = blur_cache {
                    if cache.matches(sig, (x0, y0, cw, ch)) {
                        for yy in 0..ch {
                            let sr = yy * cw;
                            let dr = (y0 + yy) * bw + x0;
                            back[dr..dr + cw].copy_from_slice(&cache.pixels[sr..sr + cw]);
                        }
                        used_cache = true;
                    }
                }
                if !used_cache {
                    let size = (w.sw.max(1) as usize)
                        .saturating_mul(w.sh.max(1) as usize)
                        .min(bw * bh);
                    if blur_a.len() < size {
                        blur_a.resize(size, 0);
                        blur_b.resize(size, 0);
                    }
                    blur_region(
                        back,
                        bw,
                        bh,
                        w.cx,
                        w.cy,
                        w.sw,
                        w.sh,
                        fx.blur_radius,
                        fx.blur_iters,
                        blur_a,
                        blur_b,
                    );
                    if let Some((cache, sig)) = blur_cache {
                        if cw > 0 && ch > 0 {
                            let total = cw * ch;
                            if cache.pixels.len() < total {
                                cache.pixels.resize(total, 0);
                            }
                            for yy in 0..ch {
                                let dr = yy * cw;
                                let sr = (y0 + yy) * bw + x0;
                                cache.pixels[dr..dr + cw].copy_from_slice(&back[sr..sr + cw]);
                            }
                            cache.sig = sig;
                            cache.rect = (x0, y0, cw, ch);
                            cache.valid = true;
                        }
                    }
                }
            }
            let src = unsafe { core::slice::from_raw_parts(w.buf_ptr as *const u32, want) };
            let argb = w.format == FORMAT_ARGB8888;
            if argb && !*argb_blit_logged {
                libdunit::println(&alloc::format!(
                    "gui_server: argb blit (client format={}, per-pixel src-over)",
                    w.format
                ));
                *argb_blit_logged = true;
            }
            if w.sw == w.surface_w && w.sh == w.surface_h {
                blit_surface(
                    back,
                    bw,
                    bh,
                    w.cx,
                    w.cy,
                    src,
                    w.sw as usize,
                    w.sh as usize,
                    argb,
                    a as u8,
                );
            } else {
                for y in (-w.cy).max(0)..w.sh.min(bh as i32 - w.cy) {
                    for x in (-w.cx).max(0)..w.sw.min(bw as i32 - w.cx) {
                        let pixel = src[(y as i64 * w.surface_h as i64 / w.sh as i64) as usize
                            * w.surface_w as usize
                            + (x as i64 * w.surface_w as i64 / w.sw as i64) as usize];
                        let alpha = if argb { pixel >> 24 } else { 255 };
                        blend_pixel(
                            back,
                            bw,
                            bh,
                            w.cx + x,
                            w.cy + y,
                            ((alpha * a as u32 / 255) << 24) | (pixel & 0x00ff_ffff),
                        );
                    }
                }
            }
        }
    }
}
