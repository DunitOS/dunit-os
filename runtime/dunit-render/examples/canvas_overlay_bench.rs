//! SDK canvas overlay workloads. --pixels writes their exact output ARGB.
use dunit_render::Surface;
use dunit_ui::Rect;
use std::{
    hint::black_box,
    io::{self, Write},
    time::Instant,
};

const WIDTH: usize = 1280;
const HEIGHT: usize = 720;
const TRIALS: usize = 5;

#[derive(Clone, Copy)]
enum Scene {
    Opaque,
    Sparse,
    Mixed,
    Clipped,
}

impl Scene {
    fn source(self) -> Vec<u32> {
        (0..(WIDTH * HEIGHT) as u32)
            .map(|index| {
                let key = index.wrapping_mul(0xda92_6bb3);
                let alpha = match self {
                    Self::Opaque => 255,
                    Self::Sparse if index % 123 < 111 => 0,
                    _ => key >> 24,
                };
                let premul = |shift: u32| ((key >> shift) & 255) * alpha / 255;
                (alpha << 24) | (premul(16) << 16) | (premul(8) << 8) | premul(0)
            })
            .collect()
    }

    fn paint(self, source: &[u32], output: &mut [u32], stride: usize) {
        let mut surface = Surface::new(output, WIDTH, HEIGHT);
        surface.stride = stride;
        let draw = |surface: &mut Surface<'_>| {
            assert!(surface.blit_premultiplied(source, WIDTH, HEIGHT));
        };
        if matches!(self, Self::Clipped) {
            surface.with_clip(
                Rect {
                    x: 127.,
                    y: 137.,
                    w: 349.,
                    h: 77.,
                },
                draw,
            );
        } else {
            draw(&mut surface);
        }
    }
}

fn main() -> io::Result<()> {
    let mut args = std::env::args_os().skip(1);
    let dump = match args.next() {
        None => false,
        Some(arg) if arg == "--pixels" && args.next().is_none() => true,
        _ => return Err(io::Error::other("usage: canvas_overlay_bench [--pixels]")),
    };
    let mut out = io::BufWriter::new(io::stdout().lock());
    for (name, scene, stride, iterations) in [
        ("opaque", Scene::Opaque, WIDTH, 48),
        ("sparse", Scene::Sparse, WIDTH, 48),
        ("mixed", Scene::Mixed, WIDTH, 12),
        ("clipped-mixed", Scene::Clipped, WIDTH + 13, 256),
    ] {
        let source = scene.source();
        let mut output: Vec<_> = (0..(stride * HEIGHT) as u32)
            .map(|n| n.wrapping_mul(0x7d36_5f13))
            .collect();
        if dump {
            scene.paint(&source, &mut output, stride);
            for pixel in output {
                out.write_all(&pixel.to_le_bytes())?;
            }
            continue;
        }
        let mut trial = || {
            for _ in 0..iterations {
                scene.paint(black_box(&source), black_box(&mut output), black_box(stride));
            }
        };
        trial();
        let samples: [u128; TRIALS] = std::array::from_fn(|_| {
            let time = Instant::now();
            trial();
            time.elapsed().as_nanos()
        });
        writeln!(
            out,
            "{{\"case\":\"{name}\",\"iterations\":{iterations},\"samples_ns\":{samples:?}}}"
        )?;
    }
    out.flush()
}
