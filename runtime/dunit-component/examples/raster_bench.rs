//! Fixed raster, damage, cache, and copy workloads. Times are host wall clock.
#[allow(dead_code)]
#[path = "../../../userspace/system_apps/gui_server/src/composite.rs"]
mod composite;
#[allow(dead_code)]
#[path = "../../../userspace/system_apps/gui_server/src/damage_plan.rs"]
mod damage;

use dunit_render::blur::{box_h, box_v};
use dunit_text::{Font, GlyphCache};
use std::{hint::black_box, time::Instant};

const PIXELS: usize = 1920 * 1080;
const ASSET: &str = include_str!("../../../assets/icons/aqua/gui_files.svg");

fn bench(name: &str, iterations: usize, mut f: impl FnMut()) {
    for _ in 0..iterations {
        f();
    }
    let samples: Vec<_> = (0..5)
        .map(|_| {
            let started = Instant::now();
            for _ in 0..iterations {
                f();
            }
            started.elapsed().as_nanos()
        })
        .collect();
    println!("{{\"case\":\"{name}\",\"iterations\":{iterations},\"samples_ns\":{samples:?}}}");
}

fn damage_planning() {
    use damage::{Rect, Surface, Update};
    let mut planner = damage::Planner::default();
    let surfaces: Vec<_> = (0..12)
        .map(|n| {
            let content = Rect {
                x: n * 100,
                y: n * 60,
                w: 400,
                h: 240,
            };
            Surface {
                content,
                cover: content,
                width: 400,
                height: 240,
                opaque: true,
            }
        })
        .collect();
    let updates: Vec<_> = (0..12)
        .map(|surface| Update {
            surface,
            rect: Rect {
                x: 10,
                y: 10,
                w: 64,
                h: 32,
            },
        })
        .collect();
    assert_eq!(
        planner.plan(&surfaces, &updates, &[], 1920, 1080)
            .unwrap()
            .pixels,
        12 * 64 * 32
    );
    bench("damage-uncovered", 10_000, || {
        black_box(planner.plan(
            black_box(&surfaces),
            &updates,
            &[],
            1920,
            1080,
        ));
    });
    let covered = [Update {
        surface: 0,
        rect: Rect {
            x: 200,
            y: 100,
            w: 64,
            h: 32,
        },
    }];
    assert!(planner.plan(&surfaces, &covered, &[], 1920, 1080).is_none());
    bench("damage-occluded", 10_000, || {
        black_box(planner.plan(
            black_box(&surfaces),
            &covered,
            &[],
            1920,
            1080,
        ));
    });
}

fn glyphs() {
    let font =
        Font::parse(include_bytes!("../../../assets/fonts/DejaVuSans.ttf").to_vec()).unwrap();
    let ids: Vec<_> = "Layout, cache and damage!"
        .chars()
        .map(|c| font.glyph_index(c))
        .collect();
    let mut cache = GlyphCache::default();
    for &id in &ids {
        let raw = font.rasterize(id, 18.0);
        let cached = cache.rasterize(&font, id, 18.0);
        assert_eq!(
            raw.as_ref().map(|glyph| &glyph.coverage),
            cached.as_ref().map(|glyph| &glyph.coverage)
        );
    }
    bench("glyphs-rasterize", 128, || {
        for &id in &ids {
            black_box(font.rasterize(id, 18.0));
        }
    });
    bench("glyphs-warm-cache", 128, || {
        for &id in &ids {
            black_box(cache.rasterize(&font, id, 18.0));
        }
    });
    println!(
        "{{\"glyph_cache_entries\":{},\"glyph_cache_bytes\":{}}}",
        cache.len(),
        cache.coverage_bytes()
    );
}

fn main() {
    damage_planning();
    glyphs();
    let icon = dunit_svg::render(ASSET, 64, 64).unwrap();
    assert!(icon.iter().any(|pixel| pixel >> 24 != 0));
    bench("svg-icon-64", 64, || {
        black_box(dunit_svg::render(black_box(ASSET), 64, 64).unwrap());
    });

    let src: Vec<_> = (0..PIXELS)
        .map(|i| (i as u32).wrapping_mul(0x71ba39) | 0x40000000)
        .collect();
    let base = vec![0xff703020; PIXELS];
    let mut scalar = base.clone();
    let mut vector = base;
    for (dst, &src) in scalar.iter_mut().zip(&src) {
        *dst = composite::blend(*dst, src);
    }
    composite::blend_span(&mut vector, &src);
    assert_eq!(scalar, vector);
    bench("argb-scalar-1080p", 16, || {
        for (dst, &src) in black_box(&mut scalar).iter_mut().zip(&src) {
            *dst = composite::blend(*dst, src);
        }
    });
    bench("argb-dispatch-1080p", 16, || {
        composite::blend_span(black_box(&mut vector), &src);
    });
    assert_eq!(scalar, vector);
    bench("copy-1080p", 32, || {
        black_box(&mut vector).copy_from_slice(black_box(&src));
    });
    let mut horizontal = vec![0; PIXELS];
    bench("blur-1080p-radius-12", 4, || {
        box_h(black_box(&src), &mut horizontal, 1920, 1080, 12);
        box_v(&horizontal, black_box(&mut vector), 1920, 1080, 12);
    });
}
