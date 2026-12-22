//! Opt-in native canvas font fallback. This is coverage/advance lookup, not shaping.

use alloc::{vec, vec::Vec};
use core::{cell::RefCell, ops::Range};
use dunit_style::value::Color;
use dunit_text::{Font, GlyphCache, GlyphId};
use dunit_widgets::TextEditor;
use unicode_segmentation::UnicodeSegmentation;

use crate::{visual_lines::wrap_ranges, Surface, VisualLine, VisualLines};

/// Technical cap on retained faces and their separate coverage caches.
pub const MAX_FONT_CATALOG_FACES: usize = 8;

struct Face {
    font: Font,
    cache: RefCell<GlyphCache>,
}

/// A nonempty ordered set of parsed, caller-supplied TrueType faces.
/// Complete graphemes prefer the first face covering every scalar.
pub struct FontCatalog {
    faces: Vec<Face>,
}

impl FontCatalog {
    pub fn from_faces(fonts: Vec<Font>) -> Option<Self> {
        if fonts.is_empty() || fonts.len() > MAX_FONT_CATALOG_FACES {
            return None;
        }
        let faces = fonts
            .into_iter()
            .map(|font| Face {
                font,
                cache: RefCell::new(GlyphCache::default()),
            })
            .collect();
        Some(Self { faces })
    }

    /// Build a single left-to-right canvas line. Use the same input limit and
    /// control-character rules as the single-line editor. Caret stops, paint
    /// and selection use the same positions. No shaping, kerning or bidi.
    pub fn layout_line(&self, text: &str, px: f32) -> Option<CatalogLine<'_>> {
        if !TextEditor::valid_text(text) || !px.is_finite() || px <= 0. {
            return None;
        }
        let mut glyphs = Vec::new();
        let mut stops = vec![(0, 0.)];
        let mut x = 0.;
        for (byte, cluster) in text.grapheme_indices(true) {
            self.resolve_cluster(cluster, px, |face, glyph, advance| {
                glyphs.push(PositionedGlyph { face, glyph, x });
                x += advance;
            });
            stops.push((byte + cluster.len(), x));
        }
        if !x.is_finite() {
            return None;
        }
        Some(CatalogLine {
            catalog: self,
            visual: VisualLine::unwrapped(stops),
            glyphs,
            px,
        })
    }

    /// Wrap explicit LF-separated lines using resolved fallback advances.
    /// Oversized graphemes keep their own row; offsets remain UTF-8 bytes.
    /// This opt-in canvas layout does not shape or reorder text.
    pub fn layout_wrapped(&self, text: &str, px: f32, width: f32) -> Option<CatalogLines<'_>> {
        if !TextEditor::valid_multiline_text(text)
            || !px.is_finite() || px <= 0. || !width.is_finite() || width < 0.
        {
            return None;
        }

        let mut lines = Vec::new();
        let mut glyphs = Vec::new();
        let mut glyph_rows = Vec::new();
        let mut clusters = Vec::new();
        let mut measured = Vec::new();
        let mut start = 0;
        for logical in text.split('\n') {
            clusters.clear();
            measured.clear();
            for (offset, cluster) in logical.grapheme_indices(true) {
                let glyph_start = measured.len();
                let mut advance = 0.;
                self.resolve_cluster(cluster, px, |face, glyph, width| {
                    measured.push((face, glyph, width));
                    advance += width;
                });
                if !advance.is_finite() {
                    return None;
                }
                clusters.push(WrappedCluster {
                    start: start + offset,
                    end: start + offset + cluster.len(),
                    glyphs: glyph_start..measured.len(),
                    advance,
                    whitespace: cluster.chars().all(char::is_whitespace),
                });
            }

            if clusters.is_empty() {
                lines.push(VisualLine::unwrapped(vec![(start, 0.)]));
                glyph_rows.push(glyphs.len()..glyphs.len());
            }
            for row in wrap_ranges(&clusters, width, |c| (c.advance, c.whitespace)) {
                let glyph_start = glyphs.len();
                let mut stops = vec![(clusters[row.start].start, 0.)];
                let mut x = 0.;
                let soft_break = row.end < clusters.len();
                for cluster in &clusters[row] {
                    let mut offset = 0.;
                    for &(face, glyph, advance) in &measured[cluster.glyphs.clone()] {
                        glyphs.push(PositionedGlyph { face, glyph, x: x + offset });
                        offset += advance;
                    }
                    x += cluster.advance;
                    if !x.is_finite() {
                        return None;
                    }
                    stops.push((cluster.end, x));
                }
                lines.push(VisualLine::wrapped(stops, soft_break));
                glyph_rows.push(glyph_start..glyphs.len());
            }
            start += logical.len() + 1;
        }
        Some(CatalogLines { catalog: self, visual: VisualLines { lines }, glyphs, glyph_rows, px })
    }

    fn resolve_cluster(
        &self,
        cluster: &str,
        px: f32,
        mut use_glyph: impl FnMut(usize, GlyphId, f32),
    ) {
        let face = self.faces.iter()
            .position(|face| cluster.chars().all(|ch| covered(&face.font, ch).is_some()))
            .unwrap_or(0);
        let font = &self.faces[face].font;
        let scale = font.scale_for_px(px);
        for ch in cluster.chars() {
            let glyph = covered(font, ch).unwrap_or(GlyphId(0));
            use_glyph(face, glyph, font.glyph_metrics(glyph).advance as f32 * scale);
        }
    }

    fn draw_glyphs(
        &self,
        glyphs: &[PositionedGlyph],
        surface: &mut Surface<'_>,
        x: i32,
        baseline: i32,
        px: f32,
        color: Color,
    ) {
        for &PositionedGlyph { face, glyph, x: offset } in glyphs {
            let face = &self.faces[face];
            if let Some(bitmap) = face.cache.borrow_mut().rasterize(&face.font, glyph, px) {
                let ox = x.saturating_add((offset + 0.5) as i32).saturating_add(bitmap.left);
                surface.blit_glyph(&bitmap, ox, baseline.saturating_sub(bitmap.top), color);
            }
        }
    }

}

fn covered(font: &Font, ch: char) -> Option<GlyphId> {
    let glyph = font.glyph_index(ch);
    (glyph.0 != 0 && glyph.0 < font.num_glyphs()).then_some(glyph)
}

struct WrappedCluster {
    start: usize,
    end: usize,
    glyphs: Range<usize>,
    advance: f32,
    whitespace: bool,
}

struct PositionedGlyph {
    face: usize,
    glyph: GlyphId,
    x: f32,
}

/// Positioned glyphs tied to the catalog that resolved them.
pub struct CatalogLine<'a> {
    catalog: &'a FontCatalog,
    visual: VisualLine,
    glyphs: Vec<PositionedGlyph>,
    px: f32,
}

impl CatalogLine<'_> {
    /// Byte offsets and advances for caret placement, hit testing and selection.
    pub fn visual(&self) -> &VisualLine {
        &self.visual
    }

    /// Paint through normal surface clipping on a common baseline. Separate
    /// face caches keep alternating fallback runs from evicting each other.
    pub fn draw_baseline(&self, surface: &mut Surface<'_>, x: i32, baseline: i32, color: Color) {
        self.catalog.draw_glyphs(&self.glyphs, surface, x, baseline, self.px, color);
    }
}

/// A wrapped, unshaped canvas value with one shared geometry map for paint,
/// selection and caret state. It borrows the catalog's bounded glyph caches.
pub struct CatalogLines<'a> {
    catalog: &'a FontCatalog,
    visual: VisualLines,
    glyphs: Vec<PositionedGlyph>,
    glyph_rows: Vec<Range<usize>>,
    px: f32,
}

impl CatalogLines<'_> {
    pub fn visual(&self) -> &VisualLines {
        &self.visual
    }

    /// Draw one logical visual row at the supplied baseline. An empty row is
    /// valid; an out-of-range row is not painted and returns false.
    pub fn draw_row_baseline(
        &self,
        row: usize,
        surface: &mut Surface<'_>,
        x: i32,
        baseline: i32,
        color: Color,
    ) -> bool {
        let Some(range) = self.glyph_rows.get(row) else { return false };
        self.catalog.draw_glyphs(&self.glyphs[range.clone()], surface, x, baseline, self.px, color);
        true
    }
}
