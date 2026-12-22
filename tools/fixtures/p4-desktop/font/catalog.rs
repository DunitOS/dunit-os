#![no_std]
#![no_main]
extern crate alloc;

use alloc::vec;
use dunit::canvas::{
    load_font_catalog, Color, Font, Surface, MAX_FONT_CATALOG_FACES,
};
use dunit::{errno, Error, Result};

const MONO: &str = "/assets/fonts/DejaVuSansMono.ttf";
const SANS: &str = "/assets/fonts/DejaVuSans.ttf";
const MISSING: &str = "/assets/fonts/__dunit_p4_font_fixture_absent.ttf";

fn check(condition: bool, detail: &str) -> Result<()> {
    if !condition {
        dunit::println!("[P4FONT] FAIL: {}", detail)?;
        return Err(Error(errno::EINVAL));
    }
    Ok(())
}

#[dunit::main]
fn main() -> Result<()> {
    check(load_font_catalog(&[MISSING]).err() == Some(Error(errno::ENOENT)), "missing path errno")?;
    check(
        load_font_catalog(&[MONO; MAX_FONT_CATALOG_FACES + 1]).err() == Some(Error(errno::E2BIG)),
        "bounded discovery",
    )?;
    let catalog = load_font_catalog(&[MISSING, MONO, SANS])?;
    let mono = Font::load(&[MONO])?;
    let sans = Font::load(&[SANS])?;
    check(
        mono.glyph_index('😀').0 == 0
            && sans.glyph_index('😀').0 != 0
            && mono.glyph_index('\u{0342}').0 == 0
            && sans.glyph_index('\u{0342}').0 != 0,
        "distinct native font coverage",
    )?;

    let text = "Бe\u{0342}😀";
    let size = 21.;
    let line = catalog.layout_line(text, size).ok_or(Error(errno::EINVAL))?;
    let start = 'Б'.len_utf8();
    let end = start + "e\u{0342}".len();
    let x0 = line.visual().x(start);
    let x1 = line.visual().x(end);
    check(
        x1 > x0
            && line.visual().x(start + 1) == x0
            && line.visual().hit(x0 + (x1 - x0) * 0.25).index == start
            && line.visual().hit(x0 + (x1 - x0) * 0.75).index == end,
        "grapheme caret stops",
    )?;

    let (width, height) = (144, 44);
    let color = Color::rgb(215, 83, 105);
    let mut actual = vec![0u32; width * height];
    let mut expected = actual.clone();
    line.draw_baseline(&mut Surface::new(&mut actual, width, height), 8, 29, color);
    let mut pen = 0.;
    let mut surface = Surface::new(&mut expected, width, height);
    for (font, ch) in [(&mono, 'Б'), (&sans, 'e'), (&sans, '\u{0342}'), (&sans, '😀')] {
        let glyph = font.glyph_index(ch);
        if let Some(bitmap) = font.rasterize(glyph, size) {
            surface.blit_glyph(&bitmap, 8 + (pen + 0.5) as i32 + bitmap.left, 29 - bitmap.top, color);
        }
        pen += font.glyph_metrics(glyph).advance as f32 * font.scale_for_px(size);
    }
    check(
        actual.iter().any(|pixel| *pixel != 0) && actual == expected && line.visual().width == pen,
        "canvas pixels and advances match chosen faces",
    )?;
    dunit::println!("[P4FONT] native lookup, fallback pixels and grapheme stops OK")?;
    Ok(())
}
