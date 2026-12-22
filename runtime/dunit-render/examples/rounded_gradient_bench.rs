//! Fixed rounded-card raster workload. With `--pixels`, emit the first
//! output of all cases as little-endian ARGB words for exact comparison.
use dunit_render::Surface;
use dunit_style::{effects::Gradient, Color};
use dunit_ui::Rect;
use std::{
    hint::black_box,
    io::{self, Write},
    time::Instant,
};

const WIDTH: usize = 640;
const HEIGHT: usize = 360;
const ITERATIONS: usize = 24;
const TRIALS: usize = 5;

fn paint(pixels: &mut [u32], gradient: Gradient) {
    let mut surface = Surface::new(pixels, WIDTH, HEIGHT);
    let clip = Rect {
        x: 3.,
        y: 4.,
        w: 616.,
        h: 342.,
    };
    let card = Rect {
        x: -13.25,
        y: 7.25,
        w: 622.5,
        h: 348.25,
    };
    surface.with_clip(clip, |surface| {
        surface.rounded_box(card, 17.5, None, Some(gradient), 3.5, Color::rgba(215, 173, 151, 190));
    });
}

fn main() -> io::Result<()> {
    let mut args = std::env::args_os().skip(1);
    let dump = match args.next() {
        None => false,
        Some(arg) if arg == "--pixels" && args.next().is_none() => true,
        _ => return Err(io::Error::other("usage: rounded_gradient_bench [--pixels]")),
    };
    let mut output = io::BufWriter::new(io::stdout().lock());
    for (name, horizontal, a0, a1) in [
        ("vertical-opaque", false, 255, 255),
        ("vertical-alpha", false, 68, 208),
        ("horizontal-control", true, 255, 255),
    ] {
        let gradient = Gradient {
            horizontal,
            start: Color::rgba(48, 73, 110, a0),
            end: Color::rgba(129, 93, 162, a1),
        };
        let mut pixels: Vec<_> = (0..WIDTH as u32 * HEIGHT as u32)
            .map(|n| n.wrapping_mul(0x5d1b_82e7))
            .collect();
        if dump {
            paint(&mut pixels, gradient);
            for pixel in pixels {
                output.write_all(&pixel.to_le_bytes())?;
            }
            continue;
        }
        let mut trial = || {
            for _ in 0..ITERATIONS {
                paint(black_box(&mut pixels), black_box(gradient));
            }
        };
        trial();
        let samples: [u128; TRIALS] = std::array::from_fn(|_| {
            let start = Instant::now();
            trial();
            start.elapsed().as_nanos()
        });
        writeln!(output, "{{\"case\":\"{name}\",\"iterations\":{ITERATIONS},\"samples_ns\":{samples:?}}}")?;
    }
    output.flush()
}
