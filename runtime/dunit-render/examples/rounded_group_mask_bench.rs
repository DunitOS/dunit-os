//! Fixed rounded clip compositions. --pixels writes their exact output ARGB.
use dunit_render::Surface;
use dunit_ui::Rect;
use std::{
    hint::black_box,
    io::{self, Write},
    time::Instant,
};

const WIDTH: usize = 1024;
const HEIGHT: usize = 768;
const STRIDE: usize = WIDTH + 7;
const TRIALS: usize = 5;

fn paint(pixels: &mut [u32], group: Rect, radius: f32, src: u32) {
    let mut surface = Surface::new(pixels, WIDTH, HEIGHT);
    surface.stride = STRIDE;
    surface
        .with_rounded_clip(group, radius, |clip| {
            let left = group.x.max(0.) as usize;
            let right = (group.x + group.w).clamp(0., WIDTH as f32) as usize;
            for y in group.y.max(0.) as usize..(group.y + group.h).min(HEIGHT as f32) as usize {
                clip.pixels[y * STRIDE + left..y * STRIDE + right].fill(src);
            }
            Ok(())
        })
        .unwrap();
}

fn main() -> io::Result<()> {
    let mut args = std::env::args_os().skip(1);
    let dump = match args.next() {
        None => false,
        Some(arg) if arg == "--pixels" && args.next().is_none() => true,
        _ => return Err(io::Error::other("usage: rounded_group_mask_bench [--pixels]")),
    };
    let mut out = io::BufWriter::new(io::stdout().lock());
    for (name, alpha, fill_alpha, radius, iterations) in [
        ("opaque-large-mask", 255, 255, 216., 20),
        ("opaque-small-mask", 255, 255, 12., 64),
        ("equal-translucent-mask", 83, 83, 216., 20),
        ("different-alpha-mask", 83, 176, 216., 20),
    ] {
        let group = Rect {
            x: -3.,
            y: 29.,
            w: 793.,
            h: 674.,
        };
        let mut pixels: Vec<_> = (0..(STRIDE * HEIGHT) as u32)
            .map(|n| ((n.wrapping_mul(0x5d1b_82e7)) & 0x00ff_ffff) | (alpha << 24))
            .collect();
        let src: u32 = (fill_alpha << 24) | 0x19_67_c4;
        if dump {
            paint(&mut pixels, group, radius, src);
            for &pixel in &pixels {
                out.write_all(&pixel.to_le_bytes())?;
            }
            continue;
        }
        let mut output = pixels.clone();
        let mut trial = || {
            let mut nanos = 0;
            for _ in 0..iterations {
                output.copy_from_slice(&pixels);
                let start = Instant::now();
                paint(black_box(&mut output), group, radius, black_box(src));
                nanos += start.elapsed().as_nanos();
            }
            nanos
        };
        trial();
        let samples: [u128; TRIALS] = std::array::from_fn(|_| trial());
        writeln!(
            out,
            "{{\"case\":\"{name}\",\"iterations\":{iterations},\"samples_ns\":{samples:?}}}"
        )?;
    }
    out.flush()
}
