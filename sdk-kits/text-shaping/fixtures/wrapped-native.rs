#![no_std]
#![no_main]

extern crate alloc;

use core::fmt::Debug;
use dunit::{errno, Error, Result};
use dunit_text_shaping::{
    shape_line, wrap_paragraph, wrap_with_fallback, Affinity, Caret, Error as ShapeError,
    ParagraphDirection, SelectionSpan, VisualCaret, WrapError, WrapFont, MAX_FONT_BYTES,
    MAX_WRAP_ROWS, MAX_WRAP_TEXT_BYTES,
};

fn check(condition: bool, stage: &str) -> Result<()> {
    if condition {
        return Ok(());
    }
    dunit::println!("[P4-TEXT-WRAP] FAIL {}", stage)?;
    Err(Error(errno::EINVAL))
}

fn require<T, E: Debug>(value: core::result::Result<T, E>, stage: &str) -> Result<T> {
    match value {
        Ok(result) => Ok(result),
        Err(error) => {
            dunit::println!("[P4-TEXT-WRAP] FAIL {}: {:?}", stage, error)?;
            Err(Error(errno::EINVAL))
        }
    }
}

fn caret(byte: usize, affinity: Affinity) -> Caret {
    Caret { byte, affinity }
}

#[dunit::main]
fn main() -> Result<()> {
    use Affinity::{Leading, Trailing};
    use ParagraphDirection::{LeftToRight, RightToLeft};

    let sans = require(
        dunit::fs::read_bounded("/assets/fonts/DejaVuSans.ttf", MAX_FONT_BYTES),
        "stock Sans",
    )?;
    let mono = require(
        dunit::fs::read_bounded("/assets/fonts/DejaVuSansMono.ttf", MAX_FONT_BYTES),
        "stock Mono",
    )?;
    let mixed = "ABC (سَلَام) 42 Z";
    let width = require(shape_line(&sans, "(سَلَام) ", LeftToRight), "row width")?.width();
    let wrapped = require(wrap_paragraph(&sans, mixed, LeftToRight, width), "mixed rows")?;
    let rows = wrapped.rows();
    check(
        rows.iter().map(|r| r.bytes()).eq([0..4, 4..19, 19..23])
            && rows.iter().all(|r| r.line().width() <= width),
        "exact UTF-8 rows",
    )?;
    let middle = rows[1].line();
    check(
        middle.clusters().iter().map(|c| c.bytes.start).eq([4, 15, 9, 5, 17, 18])
            && middle.glyphs().iter().filter(|g| middle.clusters()[g.cluster].rtl)
                .map(|g| (g.id, g.y, g.advance)).eq([
                    (1390, 0, 1268), (1399, 450, 0), (5366, 0, 1222),
                    (1399, -300, 0), (5293, 0, 1716),
                ]),
        "mixed visual order and expected shaped Arabic glyph/mark metrics",
    )?;
    let rtl = "سَلَام (ABC Z) سَلَام";
    let rtl_width = require(shape_line(&sans, "سَلَام (ABC ", RightToLeft), "RTL row width")?.width();
    let whole = require(shape_line(&sans, rtl, RightToLeft), "unwrapped RTL contrast")?;
    let rtl_rows = require(wrap_paragraph(&sans, rtl, RightToLeft, rtl_width), "RTL wrap")?;
    check(
        rtl_rows.rows().iter().map(|r| r.bytes()).eq([0..18, 18..33])
            && whole.clusters().iter().any(|c| c.bytes == (17..18) && !c.rtl)
            && rtl_rows.rows()[0].line().clusters().iter().map(|c| (c.bytes.start, c.rtl)).eq([
                (17, true), (14, false), (15, false), (16, false), (13, true),
                (12, true), (10, true), (4, true), (0, true),
            ]),
        "L1 trailing space changes level; L2 reorders the actual row",
    )?;
    dunit::println!("[P4-TEXT-WRAP] row L1/L2 and Arabic glyph metrics passed")?;

    let prior = VisualCaret { row: 0, x: rows[0].line().width() };
    let next = VisualCaret { row: 1, x: 0 };
    let bidi = (wrapped.caret_position(caret(5, Trailing)), wrapped.caret_position(caret(5, Leading)));
    check(
        wrapped.caret_position(caret(4, Trailing)) == Some(prior)
            && wrapped.caret_position(caret(4, Leading)) == Some(next)
            && wrapped.hit(prior.row, prior.x) == Some(caret(4, Trailing))
            && wrapped.hit(next.row, next.x) == Some(caret(4, Leading))
            && matches!(bidi, (Some(a), Some(b)) if a.row == 1 && b.row == 1 && a.x < b.x
                && wrapped.hit(1, a.x - 1) == Some(caret(5, Trailing))
                && wrapped.hit(1, b.x - 1) == Some(caret(5, Leading))),
        "wrap and bidi caret affinity round trips",
    )?;
    let intervals = [SelectionSpan { row: 1, x: 0..799 }, SelectionSpan { row: 1, x: 3289..5005 }];
    check(
        require(wrapped.selection(caret(4, Leading), caret(9, Trailing)), "logical selection")?
            == intervals
            && require(wrapped.selection(caret(9, Trailing), caret(4, Leading)), "reverse selection")?
                == intervals
            && wrapped.selection(caret(11, Leading), caret(15, Trailing)) == Err(WrapError::SelectionBoundary)
            && require(wrapped.selection(caret(9, Leading), caret(15, Trailing)), "whole lam-alef")?
                == [SelectionSpan { row: 1, x: 2067..3289 }]
            && mixed.get(9..15) == Some("لَا"),
        "disjoint visual intervals and no invented lam-alef interior stop",
    )?;
    dunit::println!("[P4-TEXT-WRAP] disjoint selection and ligature affinities passed")?;

    let text = "A بٮ سَلَام 42";
    let faces = [WrapFont { bytes: &mono, width: 6200 }, WrapFont { bytes: &sans, width: 6200 }];
    let (selected, fallback) = require(wrap_with_fallback(&faces, text, LeftToRight), "fallback")?;
    let expect_sans = require(wrap_paragraph(&sans, text, LeftToRight, 6200), "Sans reference")?;
    let (ascii_face, ascii) = require(wrap_with_fallback(&faces, "abc", LeftToRight), "Mono control")?;
    check(
        shape_line(&mono, "بٮ", LeftToRight) == Err(ShapeError::MissingGlyph)
            && selected == 1 && fallback.rows().len() > 1 && fallback == expect_sans
            && ascii_face == 0
            && ascii == require(wrap_paragraph(&mono, "abc", LeftToRight, 6200), "Mono reference")?,
        "missing U+066E retries the whole paragraph, not each glyph or word",
    )?;
    dunit::println!("[P4-TEXT-WRAP] whole-face fallback and coverage control passed")?;

    let joined = "سَلَام";
    let joined_width = require(shape_line(&sans, joined, RightToLeft), "word width")?.width();
    let space_width = require(shape_line(&sans, "A ", LeftToRight), "space width")?.width();
    let bad_face = [WrapFont { bytes: &[], width: 6200 }, WrapFont { bytes: &sans, width: 6200 }];
    check(
        wrap_paragraph(&sans, joined, RightToLeft, joined_width - 1) == Err(WrapError::Unbreakable)
            && wrap_paragraph(&sans, joined, RightToLeft, 0) == Err(WrapError::Width)
            && wrap_paragraph(&sans, &"A".repeat(MAX_WRAP_TEXT_BYTES + 1), LeftToRight, width)
                == Err(WrapError::TextLimit)
            && wrap_paragraph(&sans, &"A ".repeat(65), LeftToRight, space_width) == Err(WrapError::BreakLimit)
            && wrap_paragraph(&sans, &"A ".repeat(MAX_WRAP_ROWS + 1), LeftToRight, space_width)
                == Err(WrapError::RowLimit)
            && wrap_paragraph(&sans, "A\u{202e}B", LeftToRight, width)
                == Err(WrapError::Shape(ShapeError::UnsupportedCharacter))
            && wrap_with_fallback(&bad_face, text, LeftToRight) == Err(WrapError::Shape(ShapeError::InvalidFont)),
        "overwide words, wrap limits, unsupported controls and an invalid face",
    )?;
    dunit::println!("[P4-TEXT-WRAP] invalid input and wrap limits passed")?;
    Ok(())
}
