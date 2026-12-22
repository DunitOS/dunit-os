//! Opt-in, bounded single-face Latin/Arabic shaping and bidirectional layout.
//! Positions are in font design units; x grows visually right and y grows up.
#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

use alloc::vec::Vec;
use core::ops::Range;
use rustybuzz::{script, BufferClusterLevel, Direction, Face, UnicodeBuffer};
use unicode_bidi::{BidiInfo, Level, ParagraphInfo};
use unicode_properties::{GeneralCategory, UnicodeGeneralCategory};
use unicode_script::{Script, UnicodeScript};


mod wrap;
pub use wrap::{
    wrap_paragraph, wrap_with_fallback, SelectionSpan, VisualCaret, WrapError, WrapFont,
    WrappedParagraph, WrappedRow, MAX_WRAP_FONTS, MAX_WRAP_ROWS, MAX_WRAP_TEXT_BYTES,
};
pub const MAX_FONT_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_TEXT_BYTES: usize = 4 * 1024;
pub const MAX_RUN_BYTES: usize = 512;
pub const MAX_RUNS: usize = 128;
pub const MAX_GLYPHS: usize = 4096;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    FontLimit,
    InvalidFont,
    TextLimit,
    UnsupportedCharacter,
    RunLimit,
    GlyphLimit,
    MissingGlyph,
    InvalidCluster,
    InvalidAdvance,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ParagraphDirection {
    Auto,
    LeftToRight,
    RightToLeft,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Affinity {
    /// Edge attached to the following logical cluster.
    Leading,
    /// Edge attached to the preceding logical cluster.
    Trailing,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Caret {
    pub byte: usize,
    pub affinity: Affinity,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Glyph {
    pub id: u16,
    /// Index into the line's visually ordered cluster array.
    pub cluster: usize,
    pub x: i32,
    pub y: i32,
    pub advance: i32,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Cluster {
    pub bytes: Range<usize>,
    pub x: Range<i32>,
    pub rtl: bool,
}

impl Cluster {
    fn left(&self) -> Caret {
        if self.rtl {
            Caret { byte: self.bytes.end, affinity: Affinity::Trailing }
        } else {
            Caret { byte: self.bytes.start, affinity: Affinity::Leading }
        }
    }

    fn right(&self) -> Caret {
        if self.rtl {
            Caret { byte: self.bytes.start, affinity: Affinity::Leading }
        } else {
            Caret { byte: self.bytes.end, affinity: Affinity::Trailing }
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ShapedLine {
    glyphs: Vec<Glyph>,
    clusters: Vec<Cluster>,
    width: i32,
    units_per_em: u16,
}

impl ShapedLine {
    pub fn glyphs(&self) -> &[Glyph] {
        &self.glyphs
    }

    pub fn clusters(&self) -> &[Cluster] {
        &self.clusters
    }

    pub fn width(&self) -> i32 {
        self.width
    }

    pub fn units_per_em(&self) -> u16 {
        self.units_per_em
    }

    /// Convert a logical byte edge and affinity to its visual coordinate.
    /// No stop is invented inside a shaped cluster, including a ligature.
    pub fn caret_x(&self, caret: Caret) -> Option<i32> {
        if self.clusters.is_empty() && caret.byte == 0 {
            return Some(0);
        }
        self.clusters.iter().find_map(|cluster| {
            if caret == cluster.left() {
                Some(cluster.x.start)
            } else if caret == cluster.right() {
                Some(cluster.x.end)
            } else {
                None
            }
        })
    }

    /// Hit the closest edge of the visually containing cluster. At a shared
    /// x boundary the next visually nonempty cluster wins deterministically.
    pub fn hit(&self, x: i32) -> Caret {
        for cluster in &self.clusters {
            if x < cluster.x.end {
                let midpoint = cluster.x.start + (cluster.x.end - cluster.x.start) / 2;
                return if x <= midpoint { cluster.left() } else { cluster.right() };
            }
        }
        self.clusters.last().map_or(
            Caret { byte: 0, affinity: Affinity::Leading },
            Cluster::right,
        )
    }
}

#[derive(Clone, Debug)]
struct ScriptRun {
    bytes: Range<usize>,
    script: Script,
}

fn allowed(ch: char) -> bool {
    if ch == ' ' || ch.is_ascii_graphic() {
        return true;
    }
    use GeneralCategory::*;
    matches!(ch.script(), Script::Arabic | Script::Latin | Script::Inherited)
        && matches!(
            ch.general_category(),
            UppercaseLetter | LowercaseLetter | TitlecaseLetter | ModifierLetter | OtherLetter
                | NonspacingMark | SpacingMark | EnclosingMark | DecimalNumber
                | OtherPunctuation | DashPunctuation | ConnectorPunctuation
        )
}

fn itemize(text: &str, bytes: Range<usize>, output: &mut Vec<ScriptRun>) -> Result<(), Error> {
    output.clear();
    let mut start = bytes.start;
    let mut current = Script::Common;
    for (offset, ch) in text[bytes.clone()].char_indices() {
        let next = ch.script();
        if !matches!(next, Script::Latin | Script::Arabic) {
            continue;
        }
        if current == Script::Common {
            current = next;
        } else if current != next {
            let at = bytes.start + offset;
            if output.len() + 1 >= MAX_RUNS {
                return Err(Error::RunLimit);
            }
            output.push(ScriptRun { bytes: start..at, script: current });
            start = at;
            current = next;
        }
    }
    output.push(ScriptRun { bytes: start..bytes.end, script: current });
    Ok(())
}

/// Shape one nonempty or empty paragraph with face index zero. The caller
/// supplies the same TrueType bytes to its renderer; this kit does no font
/// discovery, fallback, line breaking, rendering or editing.
pub fn shape_line(
    font: &[u8],
    text: &str,
    base: ParagraphDirection,
) -> Result<ShapedLine, Error> {
    let (face, units_per_em) = prepare(font, text)?;
    if text.is_empty() {
        return Ok(empty_line(units_per_em));
    }
    let bidi = bidi_info(text, base);
    let [paragraph] = bidi.paragraphs.as_slice() else { return Err(Error::UnsupportedCharacter) };
    shape_range(&face, units_per_em, text, &bidi, paragraph, paragraph.range.clone())
}

fn prepare<'font>(font: &'font [u8], text: &str) -> Result<(Face<'font>, u16), Error> {
    if font.len() > MAX_FONT_BYTES {
        return Err(Error::FontLimit);
    }
    if text.len() > MAX_TEXT_BYTES {
        return Err(Error::TextLimit);
    }
    if !text.chars().all(allowed) {
        return Err(Error::UnsupportedCharacter);
    }
    // Keep glyph IDs usable by the stock TrueType rasterizer: not a TTC
    // index, CFF outline, or another font face chosen implicitly.
    if !matches!(font.get(..4), Some(b"\0\x01\0\0" | b"true" | b"typ1")) {
        return Err(Error::InvalidFont);
    }
    let face = Face::from_slice(font, 0).ok_or(Error::InvalidFont)?;
    if face.tables().glyf.is_none() {
        return Err(Error::InvalidFont);
    }
    let units_per_em = u16::try_from(face.units_per_em())
        .ok()
        .filter(|&value| value != 0)
        .ok_or(Error::InvalidFont)?;
    Ok((face, units_per_em))
}

fn bidi_info(text: &str, base: ParagraphDirection) -> BidiInfo<'_> {
    let level = match base {
        ParagraphDirection::Auto => None,
        ParagraphDirection::LeftToRight => Some(Level::ltr()),
        ParagraphDirection::RightToLeft => Some(Level::rtl()),
    };
    BidiInfo::new(text, level)
}

fn empty_line(units_per_em: u16) -> ShapedLine {
    ShapedLine { glyphs: Vec::new(), clusters: Vec::new(), width: 0, units_per_em }
}

fn shape_range(
    face: &Face<'_>,
    units_per_em: u16,
    text: &str,
    bidi: &BidiInfo<'_>,
    paragraph: &ParagraphInfo,
    range: Range<usize>,
) -> Result<ShapedLine, Error> {
    let mut line = empty_line(units_per_em);
    let (levels, runs) = bidi.visual_runs(paragraph, range);
    if runs.len() > MAX_RUNS {
        return Err(Error::RunLimit);
    }
    let mut items = Vec::new();
    let mut used_runs = 0;
    for run in runs {
        if run.is_empty() || !text.is_char_boundary(run.start) || !text.is_char_boundary(run.end) {
            return Err(Error::InvalidCluster);
        }
        let rtl = levels[run.start].is_rtl();
        itemize(text, run, &mut items)?;
        used_runs += items.len();
        if used_runs > MAX_RUNS {
            return Err(Error::RunLimit);
        }
        // UAX #9 orders the level-runs; script items within one RTL level-run
        // also run visually right-to-left. Each input item keeps logical UTF-8.
        if rtl {
            for item in items.iter().rev() {
                shape_run(face, text, item, rtl, &mut line)?;
            }
        } else {
            for item in &items {
                shape_run(face, text, item, rtl, &mut line)?;
            }
        }
    }
    Ok(line)
}

fn shape_run(
    face: &Face<'_>,
    text: &str,
    item: &ScriptRun,
    rtl: bool,
    line: &mut ShapedLine,
) -> Result<(), Error> {
    if item.bytes.len() > MAX_RUN_BYTES {
        return Err(Error::RunLimit);
    }
    let mut buffer = UnicodeBuffer::new();
    buffer.push_str(&text[item.bytes.clone()]);
    buffer.set_direction(if rtl { Direction::RightToLeft } else { Direction::LeftToRight });
    buffer.set_script(match item.script {
        Script::Arabic => script::ARABIC,
        Script::Latin => script::LATIN,
        _ => script::COMMON,
    });
    buffer.set_cluster_level(BufferClusterLevel::MonotoneGraphemes);
    let shaped = rustybuzz::shape(face, &[], buffer);
    let infos = shaped.glyph_infos();
    let positions = shaped.glyph_positions();
    if infos.is_empty() || infos.len() > MAX_GLYPHS - line.glyphs.len() {
        return Err(Error::GlyphLimit);
    }

    let mut at = 0;
    let mut rtl_end = item.bytes.len();
    while at < infos.len() {
        let first = infos[at].cluster as usize;
        let mut next = at + 1;
        while next < infos.len() && infos[next].cluster as usize == first {
            next += 1;
        }
        let end = if rtl { rtl_end } else {
            infos.get(next).map_or(item.bytes.len(), |info| info.cluster as usize)
        };
        if first >= end || end > item.bytes.len()
            || !text.is_char_boundary(item.bytes.start + first)
            || !text.is_char_boundary(item.bytes.start + end)
            || (!rtl && at == 0 && first != 0)
            || (rtl && next == infos.len() && first != 0)
        {
            return Err(Error::InvalidCluster);
        }
        let x = line.width;
        let cluster = line.clusters.len();
        for (info, pos) in infos[at..next].iter().zip(&positions[at..next]) {
            if info.glyph_id == 0 {
                return Err(Error::MissingGlyph);
            }
            line.glyphs.push(Glyph {
                id: u16::try_from(info.glyph_id).map_err(|_| Error::InvalidCluster)?,
                cluster,
                x: line.width.checked_add(pos.x_offset).ok_or(Error::InvalidAdvance)?,
                y: pos.y_offset,
                advance: pos.x_advance,
            });
            line.width = line.width.checked_add(pos.x_advance).ok_or(Error::InvalidAdvance)?;
        }
        if line.width < x {
            return Err(Error::InvalidAdvance);
        }
        line.clusters.push(Cluster {
            bytes: item.bytes.start + first..item.bytes.start + end,
            x: x..line.width,
            rtl,
        });
        rtl_end = first;
        at = next;
    }
    Ok(())
}
