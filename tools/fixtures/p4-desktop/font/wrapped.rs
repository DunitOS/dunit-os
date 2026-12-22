#![no_std]
#![no_main]
extern crate alloc;

use alloc::vec;
use dunit::canvas::{load_font_catalog, Color, Font, Surface};
use dunit::{errno, Error, Result};

const MONO: &str = "/assets/fonts/DejaVuSansMono.ttf";
const SANS: &str = "/assets/fonts/DejaVuSans.ttf";

fn check(condition: bool, detail: &str) -> Result<()> {
    if !condition {
        dunit::println!("[P4-FONT-WRAP] FAIL {}", detail)?;
        return Err(Error(errno::EINVAL));
    }
    Ok(())
}

#[dunit::main]
fn main() -> Result<()> {
    let catalog = load_font_catalog(&[MONO, SANS])?;
    let mono = Font::load(&[MONO])?;
    let sans = Font::load(&[SANS])?;
    check(mono.glyph_index('😀').0 == 0 && sans.glyph_index('😀').0 != 0
          && mono.glyph_index('\u{0342}').0 == 0 && sans.glyph_index('\u{0342}').0 != 0,
          "real fallback glyphs")?;
    let size = 21.;
    let width = mono.text_width("i ", size);
    let sample = "i e\u{0342}😀\n\nЯ\n";
    let layout = catalog.layout_wrapped(sample, size, width).ok_or(Error(errno::EINVAL))?;
    let visual = layout.visual();
    let expected = ["i ", "e\u{0342}", "😀", "", "Я", ""];
    check(visual.lines.len() == expected.len(), "row count")?;
    let upstream = visual.hit(0, width);
    let downstream = visual.hit(1, 0.);
    let cluster = &visual.lines[1];
    let before = visual.hit(1, cluster.width * 0.25).index;
    let after = visual.hit(1, cluster.width * 0.75).index;
    check(upstream.index == downstream.index
          && visual.position(upstream) == (width, 0)
          && visual.position(downstream) == (0., 1)
          && sample.get(before..after) == Some(expected[1])
          && cluster.x(before + 1) == 0., "two affinities and whole combining selection")?;

    let (w, h) = (90, 156);
    let ink = Color::rgb(215, 83, 105);
    let mut pixels = vec![0u32; w * h];
    let mut reference = pixels.clone();
    let mut actual = Surface::new(&mut pixels, w, h);
    let mut from_faces = Surface::new(&mut reference, w, h);
    for (row, text) in expected.iter().enumerate() {
        let line = &visual.lines[row];
        let font = if row == 1 || row == 2 { &sans } else { &mono };
        let baseline = 22 + row as i32 * 24;
        check(sample.get(line.start..line.end) == Some(*text)
              && line.soft_break == (row < 2)
              && line.width == font.text_width(text, size), "exact row bytes and advances")?;
        check(layout.draw_row_baseline(row, &mut actual, 7, baseline, ink), "draw existing row")?;
        font.draw_baseline(&mut from_faces, 7, baseline, size, text, ink);
    }
    check(pixels == reference && pixels.iter().any(|pixel| *pixel != 0), "independent face pixels")?;
    dunit::println!("[P4-FONT-WRAP] exact fallback rows, pixels and caret affinities passed")?;
    Ok(())
}
