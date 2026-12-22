use alloc::vec;
use alloc::vec::Vec;
use core::ops::Range;

use super::{bidi_info, empty_line, prepare, shape_range, Caret, Error, ParagraphDirection, ShapedLine, MAX_GLYPHS};

pub const MAX_WRAP_TEXT_BYTES: usize = super::MAX_RUN_BYTES;
pub const MAX_WRAP_ROWS: usize = 32;
pub const MAX_WRAP_FONTS: usize = 2;
const MAX_BREAKS: usize = 64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WrapError {
    Shape(Error),
    Width,
    TextLimit,
    BreakLimit,
    RowLimit,
    FaceLimit,
    Unbreakable,
    SelectionBoundary,
}

impl From<Error> for WrapError {
    fn from(error: Error) -> Self {
        Self::Shape(error)
    }
}

/// Caller chooses a width in this face's design units for the same display area.
pub struct WrapFont<'font> {
    pub bytes: &'font [u8],
    pub width: i32,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WrappedRow {
    bytes: Range<usize>,
    line: ShapedLine,
}

impl WrappedRow {
    pub fn bytes(&self) -> Range<usize> {
        self.bytes.clone()
    }

    /// The line's cluster byte offsets are absolute within the input paragraph.
    pub fn line(&self) -> &ShapedLine {
        &self.line
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct VisualCaret {
    pub row: usize,
    pub x: i32,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SelectionSpan {
    pub row: usize,
    pub x: Range<i32>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WrappedParagraph {
    rows: Vec<WrappedRow>,
}

impl WrappedParagraph {
    pub fn rows(&self) -> &[WrappedRow] {
        &self.rows
    }

    pub fn caret_position(&self, caret: Caret) -> Option<VisualCaret> {
        self.rows.iter().enumerate().find_map(|(row, item)| {
            item.line.caret_x(caret).map(|x| VisualCaret { row, x })
        })
    }

    pub fn hit(&self, row: usize, x: i32) -> Option<Caret> {
        self.rows.get(row).map(|item| item.line.hit(x))
    }

    /// Convert a logical selection to ordered visual intervals. Both ends
    /// must be legal shaped carets; bidi selections may have holes in a row.
    pub fn selection(&self, anchor: Caret, head: Caret) -> Result<Vec<SelectionSpan>, WrapError> {
        if self.caret_position(anchor).is_none() || self.caret_position(head).is_none() {
            return Err(WrapError::SelectionBoundary);
        }
        let bytes = anchor.byte.min(head.byte)..anchor.byte.max(head.byte);
        let mut spans: Vec<SelectionSpan> = Vec::new();
        for (row, item) in self.rows.iter().enumerate() {
            if item.bytes.end <= bytes.start || item.bytes.start >= bytes.end {
                continue;
            }
            for cluster in item.line.clusters() {
                if cluster.bytes.start < bytes.start || cluster.bytes.end > bytes.end
                    || cluster.x.is_empty()
                {
                    continue;
                }
                if let Some(span) = spans.last_mut().filter(|s| s.row == row && s.x.end == cluster.x.start) {
                    span.x.end = cluster.x.end;
                } else {
                    spans.push(SelectionSpan { row, x: cluster.x.clone() });
                }
            }
        }
        Ok(spans)
    }
}

/// Greedy soft wrap at an existing shaped-cluster edge after ASCII space.
/// The separator belongs to the preceding row and is not dropped. An
/// unbreakable segment that does not fit is rejected, never split by glyph.
/// Resolve UAX #9 over the paragraph once; recompute visual ordering and
/// OpenType shaping for each candidate row using its paragraph levels.
pub fn wrap_paragraph(
    font: &[u8],
    text: &str,
    base: ParagraphDirection,
    width: i32,
) -> Result<WrappedParagraph, WrapError> {
    if width <= 0 {
        return Err(WrapError::Width);
    }
    if text.len() > MAX_WRAP_TEXT_BYTES {
        return Err(WrapError::TextLimit);
    }
    let (face, units) = prepare(font, text)?;
    if text.is_empty() {
        return Ok(WrappedParagraph { rows: vec![WrappedRow { bytes: 0..0, line: empty_line(units) }] });
    }
    let bidi = bidi_info(text, base);
    let [para] = bidi.paragraphs.as_slice() else { return Err(Error::UnsupportedCharacter.into()) };
    let shape = |bytes| shape_range(&face, units, text, &bidi, para, bytes);
    let whole = shape(0..text.len())?;
    if whole.width() <= width {
        return Ok(WrappedParagraph { rows: vec![WrappedRow { bytes: 0..text.len(), line: whole }] });
    }
    let mut ends = Vec::new();
    for c in whole.clusters() {
        let end = c.bytes.end;
        if end == text.len() || text.as_bytes()[end - 1] == b' ' {
            if ends.len() == MAX_BREAKS {
                return Err(WrapError::BreakLimit);
            }
            ends.push(end);
        }
    }
    ends.sort_unstable();
    drop(whole);
    let mut rows = Vec::new();
    let mut retained_glyphs = 0;
    let mut start = 0;
    let mut cursor = 0;
    while start < text.len() {
        if rows.len() == MAX_WRAP_ROWS {
            return Err(WrapError::RowLimit);
        }
        let mut best = None;
        // The first overflowing candidate is retried once from the next
        // row's start. Total shaping passes are bounded by one preliminary
        // paragraph + MAX_BREAKS successful candidates + MAX_WRAP_ROWS overflows.
        while let Some(&end) = ends.get(cursor) {
            let layout = shape(start..end)?;
            if layout.width() > width {
                break;
            }
            best = Some(WrappedRow { bytes: start..end, line: layout });
            cursor += 1;
        }
        let row = best.ok_or(WrapError::Unbreakable)?;
        if row.line.glyphs().len() > MAX_GLYPHS - retained_glyphs {
            return Err(Error::GlyphLimit.into());
        }
        retained_glyphs += row.line.glyphs().len();
        start = row.bytes.end;
        rows.push(row);
    }
    Ok(WrappedParagraph { rows })
}

/// Pick the first supplied face that covers the *whole* paragraph, never an
/// individual glyph or word. Only a genuine missing glyph invokes fallback;
/// malformed fonts, unsupported text and width work limits are not hidden.
pub fn wrap_with_fallback(
    fonts: &[WrapFont<'_>],
    text: &str,
    base: ParagraphDirection,
) -> Result<(usize, WrappedParagraph), WrapError> {
    if fonts.is_empty() || fonts.len() > MAX_WRAP_FONTS {
        return Err(WrapError::FaceLimit);
    }
    for (index, font) in fonts.iter().enumerate() {
        match wrap_paragraph(font.bytes, text, base, font.width) {
            Err(WrapError::Shape(Error::MissingGlyph)) => {}
            Err(error) => return Err(error),
            Ok(paragraph) => return Ok((index, paragraph)),
        }
    }
    Err(WrapError::Shape(Error::MissingGlyph))
}
