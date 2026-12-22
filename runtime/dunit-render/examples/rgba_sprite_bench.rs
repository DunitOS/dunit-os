//! Fixed software straight-RGBA blit scenes, using the shipped 32px Files
//! icons and Files spacing. With --pixels emit both complete LE ARGB buffers,
//! including destination stride padding, in full then nested-damage order.
use dunit_render::Surface;
use dunit_ui::Rect;
use std::{hint::black_box, io::{self, Write}, time::Instant};

const W: usize = 430;
const H: usize = 334;
const STRIDE: usize = 441;
const ICON: usize = 32;
const ITERATIONS: usize = 96;
const TRIALS: usize = 5;
const ASSETS: [&[u8; ICON * ICON * 4]; 3] = [
    include_bytes!("../../../assets/icons/breeze/mime_folder.rgba"),
    include_bytes!("../../../assets/icons/breeze/mime_text.rgba"),
    include_bytes!("../../../assets/icons/breeze/mime_image.rgba"),
];
const VIEW: Rect = Rect { x: 25.0, y: 20.0, w: 380.0, h: 290.0 };
const DAMAGE: Rect = Rect { x: 55.0, y: 116.0, w: 311.0, h: 5.0 };

fn paint(pixels: &mut [u32], clipped: bool) {
    let mut surface = Surface::new(pixels, W, H);
    surface.stride = STRIDE;
    let grid = |s: &mut Surface<'_>| {
        for row in 0..4 {
            for col in 0..4 {
                let source = black_box(ASSETS[(row * 4 + col) as usize % ASSETS.len()]);
                s.blit_image(44 + 100 * col, 36 + 72 * row, source, ICON, ICON);
            }
        }
    };
    if clipped {
        surface.with_clip(VIEW, |s| s.with_clip(DAMAGE, grid));
    } else {
        grid(&mut surface);
    }
}

fn main() -> io::Result<()> {
    let mut args = std::env::args_os().skip(1);
    let dump = match args.next() {
        None => false,
        Some(arg) if arg == "--pixels" && args.next().is_none() => true,
        _ => return Err(io::Error::other("usage: rgba_sprite_bench [--pixels]")),
    };
    let initial: Vec<_> = (0..STRIDE * H)
        .map(|i| (i as u32).wrapping_mul(0x9e37_79b9) ^ 0x7d32_5487)
        .collect();
    let mut output = io::BufWriter::new(io::stdout().lock());
    for (name, clipped) in [("full", false), ("nested-damage", true)] {
        let mut pixels = initial.clone();
        paint(&mut pixels, clipped);
        assert!(pixels != initial, "fixed {name} scene did not paint");
        if dump {
            for p in pixels {
                output.write_all(&p.to_le_bytes())?;
            }
            continue;
        }
        let mut trial = || {
            for _ in 0..ITERATIONS {
                paint(black_box(&mut pixels), clipped);
            }
        };
        trial();
        let ns: [u128; TRIALS] = std::array::from_fn(|_| {
            let start = Instant::now();
            trial();
            start.elapsed().as_nanos()
        });
        writeln!(output, "{{\"scene\":\"{name}\",\"iterations\":{ITERATIONS},\"samples_ns\":{ns:?}}}")?;
    }
    output.flush()
}
