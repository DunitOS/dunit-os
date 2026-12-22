//! Opt-in native canvas font fallback. This is coverage/advance lookup, not shaping.

use alloc::{vec, vec::Vec};
use core::cell::RefCell;
use dunit_style::value::Color;
use dunit_text::{Font, GlyphCache, GlyphId};
use dunit_widgets::TextEditor;
use unicode_segmentation::UnicodeSegmentation;

use crate::{Surface, VisualLine};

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
            let face = self
                .faces
                .iter()
                .position(|face| cluster.chars().all(|ch| covered(&face.font, ch).is_some()))
                .unwrap_or(0);
            let font = &self.faces[face].font;
            let scale = font.scale_for_px(px);
            for ch in cluster.chars() {
                let glyph = covered(font, ch).unwrap_or(GlyphId(0));
                glyphs.push(PositionedGlyph { face, glyph, x });
                x += font.glyph_metrics(glyph).advance as f32 * scale;
            }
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
}

fn covered(font: &Font, ch: char) -> Option<GlyphId> {
    let glyph = font.glyph_index(ch);
    (glyph.0 != 0 && glyph.0 < font.num_glyphs()).then_some(glyph)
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
        for &PositionedGlyph {
            face,
            glyph,
            x: offset,
        } in &self.glyphs
        {
            let face = &self.catalog.faces[face];
            if let Some(bitmap) = face.cache.borrow_mut().rasterize(&face.font, glyph, self.px) {
                let ox = x
                    .saturating_add((offset + 0.5) as i32)
                    .saturating_add(bitmap.left);
                surface.blit_glyph(&bitmap, ox, baseline.saturating_sub(bitmap.top), color);
            }
        }
    }
}
