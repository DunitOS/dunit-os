#![no_std]
#![no_main]

extern crate alloc;
use alloc::vec;
use dunit::canvas::{Color, Font, Surface};
use dunit::{errno, Error, Result};
use dunit_text::GlyphId;
use dunit_text_shaping::{
    shape_line, Affinity, Caret, Error as ShapeError, ParagraphDirection, MAX_FONT_BYTES,
    MAX_RUN_BYTES, MAX_RUNS, MAX_TEXT_BYTES,
};

fn check(condition: bool, stage: &str) -> Result<()> {
    if !condition {
        dunit::println!("[P4-TEXT-KIT] FAIL {}", stage)?;
        return Err(Error(errno::EINVAL));
    }
    Ok(())
}

#[dunit::main]
fn main() -> Result<()> {
    let path = "/assets/fonts/DejaVuSans.ttf";
    let bytes = dunit::fs::read_bounded(path, MAX_FONT_BYTES)?;
    let shape = |value, base| shape_line(&bytes, value, base).map_err(|_| Error(errno::EINVAL));
    let arabic = "سَلَام";
    let line = shape(arabic, ParagraphDirection::Auto)?;
    let expected = [
        (1390, 0, 0, 0, 1268),
        (1399, 1, 1623, 450, 0),
        (5366, 1, 1268, 0, 1222),
        (1399, 2, 2628, -300, 0),
        (5293, 2, 2490, 0, 1716),
    ];
    check(line.units_per_em() == 2048 && line.width() == 4206
          && line.glyphs().iter().map(|g| (g.id, g.cluster, g.x, g.y, g.advance)).eq(expected),
          "Arabic HarfBuzz reference glyphs, mark offsets and advances")?;
    check(line.clusters().iter().map(|c| c.bytes.clone()).eq([10..12, 4..10, 0..4])
          && line.caret_x(Caret { byte: 8, affinity: Affinity::Leading }).is_none()
          && arabic.get(line.hit(2400).byte..line.hit(1300).byte) == Some("لَا"),
          "whole ligature selection")?;

    let mixed = "ABC (سَلَام) 42";
    let bidi = shape(mixed, ParagraphDirection::LeftToRight)?;
    let previous = Caret { byte: 5, affinity: Affinity::Trailing };
    let following = Caret { byte: 5, affinity: Affinity::Leading };
    let positions = (bidi.caret_x(previous), bidi.caret_x(following));
    check(matches!(positions, (Some(a), Some(b)) if a < b
                   && bidi.hit(a - 1) == previous && bidi.hit(b - 1) == following)
          && bidi.clusters().iter().map(|c| c.bytes.start).eq([0, 1, 2, 3, 4, 15, 9, 5, 17, 18, 19, 20]),
          "bidi visual runs preserve digits and both caret hit-test affinities")?;

    let probe = |value| shape_line(&bytes, value, ParagraphDirection::Auto);
    let far_text = "A".repeat(MAX_TEXT_BYTES + 1);
    let far_run = "A".repeat(MAX_RUN_BYTES + 1);
    let far_runs = "aب".repeat(MAX_RUNS + 1);
    check(probe(&far_text) == Err(ShapeError::TextLimit)
          && probe(&far_run) == Err(ShapeError::RunLimit)
          && probe(&far_runs) == Err(ShapeError::RunLimit),
          "oversized text, shaped run and visual run count")?;
    for unsupported in ["a\nb", "a\u{202e}b", "\u{0915}", "😀", "س\u{200d}م"] {
        check(probe(unsupported) == Err(ShapeError::UnsupportedCharacter),
              "unsupported script, break and format controls")?;
    }
    check(shape_line(&[], "a", ParagraphDirection::Auto) == Err(ShapeError::InvalidFont)
          && shape_line(&vec![0; MAX_FONT_BYTES + 1], "a", ParagraphDirection::Auto)
              == Err(ShapeError::FontLimit),
          "malformed and oversized font bytes")?;

    let font = Font::parse(bytes)?;
    let (w, h) = (100, 45);
    let mut actual = vec![0u32; w * h];
    let mut oracle = actual.clone();
    let mut actual_surface = Surface::new(&mut actual, w, h);
    let mut oracle_surface = Surface::new(&mut oracle, w, h);
    let size = 21.;
    let scale = font.scale_for_px(size);
    let ink = Color::rgb(215, 83, 105);
    let paint = |surface: &mut Surface<'_>, id: u16, x: i32, y: i32| -> Result<()> {
        let bitmap = font.rasterize(GlyphId(id), size).ok_or(Error(errno::EINVAL))?;
        let left = 5 + (x as f32 * scale + 0.5) as i32 + bitmap.left;
        let up = y as f32 * scale;
        let baseline = 29 - if up < 0. { (up - 0.5) as i32 } else { (up + 0.5) as i32 };
        surface.blit_glyph(&bitmap, left, baseline - bitmap.top, ink);
        Ok(())
    };
    for glyph in line.glyphs() {
        paint(&mut actual_surface, glyph.id, glyph.x, glyph.y)?;
    }
    for (id, _, x, y, _) in expected {
        paint(&mut oracle_surface, id, x, y)?;
    }
    check(actual == oracle && actual.iter().any(|&pixel| pixel != 0), "reference face pixels")?;
    dunit::println!("[P4-TEXT-KIT] Arabic GSUB/GPOS pixels and ligature cluster passed")?;
    dunit::println!("[P4-TEXT-KIT] bidi digits and two caret affinities passed")?;
    dunit::println!("[P4-TEXT-KIT] invalid input and resource limits passed")?;
    Ok(())
}
