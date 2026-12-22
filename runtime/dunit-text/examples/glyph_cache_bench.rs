//! Fixed warm label and overflowing Unicode glyph cache; --masks writes exact masks.
use dunit_text::{Font, GlyphCache, GlyphId};
use std::{
    collections::BTreeSet,
    hint::black_box,
    io::{self, Write},
    time::Instant,
};

const FONT: &[u8] = include_bytes!("../../../assets/fonts/DejaVuSans.ttf");
const TRIALS: usize = 5;

fn warm(font: &Font) -> Vec<GlyphId> {
    "Layout, cache and damage! 0123456789"
        .chars()
        .map(|c| font.glyph_index(c))
        .collect()
}

fn churn(font: &Font) -> Vec<GlyphId> {
    // DejaVu Sans has enough real outline glyphs across the bundled scripts
    // to exceed the default 512 entries without synthetic IDs or NaN sizes.
    let mut seen = BTreeSet::new();
    let glyphs: Vec<_> = (0x21..0x300)
        .chain(0x370..0x530)
        .chain(0x1e00..0x1f00)
        .filter_map(char::from_u32)
        .map(|c| font.glyph_index(c))
        .filter(|&id| id.0 != 0 && seen.insert(id) && font.rasterize(id, 17.).is_some())
        .take(640)
        .collect();
    assert_eq!(glyphs.len(), 640);
    glyphs
}

fn main() -> io::Result<()> {
    let mut args = std::env::args_os().skip(1);
    let dump = match args.next() {
        None => false,
        Some(arg) if arg == "--masks" && args.next().is_none() => true,
        _ => return Err(io::Error::other("usage: glyph_cache_bench [--masks]")),
    };
    let font = Font::parse(FONT.to_vec()).unwrap();
    let mut output = io::BufWriter::new(io::stdout().lock());
    for (name, glyphs, iterations) in [("warm", warm(&font), 8192), ("churn", churn(&font), 16)] {
        let mut cache = GlyphCache::default();
        for &id in &glyphs {
            black_box(cache.rasterize(&font, id, 17.));
        }
        if dump {
            for &id in &glyphs {
                output.write_all(&id.0.to_le_bytes())?;
                if let Some(bitmap) = cache.rasterize(&font, id, 17.) {
                    for word in [
                        bitmap.width as u32,
                        bitmap.height as u32,
                        bitmap.left as u32,
                        bitmap.top as u32,
                        bitmap.coverage.len() as u32,
                    ] {
                        output.write_all(&word.to_le_bytes())?;
                    }
                    output.write_all(&bitmap.coverage)?;
                } else {
                    output.write_all(&0u32.to_le_bytes())?;
                }
            }
            output.write_all(&(cache.len() as u32).to_le_bytes())?;
            output.write_all(&(cache.coverage_bytes() as u32).to_le_bytes())?;
            continue;
        }
        let mut trial = || {
            for _ in 0..iterations {
                for &id in &glyphs {
                    black_box(cache.rasterize(&font, black_box(id), 17.));
                }
            }
        };
        trial();
        let samples: [u128; TRIALS] = std::array::from_fn(|_| {
            let time = Instant::now();
            trial();
            time.elapsed().as_nanos()
        });
        writeln!(
            output,
            "{{\"case\":\"{name}\",\"iterations\":{iterations},\"glyphs\":{},\"samples_ns\":{samples:?}}}",
            glyphs.len()
        )?;
    }
    output.flush()
}
