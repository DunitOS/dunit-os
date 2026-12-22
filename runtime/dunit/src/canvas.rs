//! Shared resources for domain-specific canvases (terminal grids, images/icons).
//! Standard controls belong to `ui::View`; this module supplies no second widget toolkit.
use crate::{Error, Result};
use alloc::{string::String, sync::Arc, vec::Vec};
use core::{cell::RefCell, ops::Deref};
pub use dunit_component::Color;
pub use dunit_render::{CatalogLine, CatalogLines, FontCatalog, Surface, MAX_FONT_CATALOG_FACES};
use dunit_text::{GlyphBitmap, GlyphCache, GlyphId};
pub use dunit_text::lookup::{FontLookup, LookupError, LookupFace};

/// Discover fonts through one caller-held directory capability. No ambient
/// lookup or subdirectory traversal; reads use anchored child capabilities.
pub fn discover_fonts(root: &crate::transfer::File) -> Result<FontLookup> {
    use crate::transfer::FileKind;
    use dunit_text::lookup::{FontReadError, LookupEntry, MAX_LOOKUP_ENTRIES};

    if root.kind != FileKind::Directory {
        return Err(Error(libdunit::ENOTDIR));
    }
    let entries = root.entries().map_err(|e| Error(e.0))?;
    if entries.len() > MAX_LOOKUP_ENTRIES {
        return Err(Error(libdunit::E2BIG));
    }
    let mut portable = Vec::with_capacity(entries.len());
    for entry in &entries {
        let name = entry.name.get(..entry.name_len).ok_or(Error(libdunit::EINVAL))?;
        let name = core::str::from_utf8(name).map_err(|_| Error(libdunit::EINVAL))?;
        portable.push(LookupEntry { name, is_file: entry.file_type == libdunit::FILE_TYPE_FILE });
    }
    FontLookup::discover(&portable, |name, limit| {
        let child = root.child(name).map_err(|_| FontReadError::Unavailable)?;
        child.read_all(limit).map_err(|error| {
            if error.0 == libdunit::EFBIG {
                FontReadError::TooLarge
            } else {
                FontReadError::Unavailable
            }
        })
    })
    .map_err(|error| Error(match error {
        LookupError::EntryLimit | LookupError::CandidateLimit | LookupError::QueryLimit => libdunit::E2BIG,
        LookupError::ByteLimit => libdunit::EFBIG,
        LookupError::NoFaces => libdunit::ENOENT,
        LookupError::InvalidLeaf | LookupError::DuplicateLeaf | LookupError::InvalidQuery => libdunit::EINVAL,
    }))
}

/// Load an ordered catalog from explicit, caller-configured native paths.
/// Like [`Font::load`], each read is bounded and unreadable/malformed files are
/// skipped. Unlike it, retain every valid face for grapheme fallback. Empty
/// path strings are ignored; more than the maximum candidates returns E2BIG
/// before filesystem access. No ambient search directories are consulted.
pub fn load_font_catalog(paths: &[&str]) -> Result<FontCatalog> {
    load_font_catalog_with(paths, |path| Font::load_one(path).map(Font::into_inner))
}

fn load_font_catalog_with(
    paths: &[&str],
    mut load: impl FnMut(&str) -> Result<dunit_text::Font>,
) -> Result<FontCatalog> {
    let candidates = paths.iter().copied().filter(|path| !path.is_empty());
    if candidates.clone().count() > MAX_FONT_CATALOG_FACES {
        return Err(Error(libdunit::E2BIG));
    }
    let mut fonts = Vec::new();
    let mut error = Error(libdunit::ENOENT);
    for path in candidates {
        match load(path) {
            Ok(font) => fonts.push(font),
            Err(e) => error = e,
        }
    }
    FontCatalog::from_faces(fonts).ok_or(error)
}

/// One renderer-owned font and bounded coverage cache, shared across its frames.
pub struct Font {
    font: dunit_text::Font,
    cache: RefCell<GlyphCache>,
}
impl Font {
    pub fn parse(bytes: Vec<u8>) -> Result<Self> {
        Ok(Self {
            font: dunit_text::Font::parse(bytes).map_err(|_| Error(libdunit::EINVAL))?,
            cache: RefCell::new(GlyphCache::default()),
        })
    }
    /// Ordered, caller-configured candidates. Every file read is bounded; both
    /// unavailable and malformed fonts advance to the next explicit candidate.
    pub fn load(paths: &[&str]) -> Result<Self> {
        let mut error = Error(libdunit::ENOENT);
        for path in paths.iter().filter(|p| !p.is_empty()) {
            match Self::load_one(path) {
                Ok(font) => return Ok(font),
                Err(e) => error = e,
            }
        }
        Err(error)
    }
    fn load_one(path: &str) -> Result<Self> {
        Self::parse(crate::fs::read_bounded(path, 4 * 1024 * 1024)?)
    }
    pub fn into_inner(self) -> dunit_text::Font {
        self.font
    }
    pub fn rasterize(&self, glyph: GlyphId, px: f32) -> Option<Arc<GlyphBitmap>> {
        self.cache.borrow_mut().rasterize(&self.font, glyph, px)
    }
    pub fn text_width(&self, text: &str, px: f32) -> f32 {
        self.font.layout_line(text, px).1
    }
    pub fn fit(&self, text: &str, px: f32, width: f32) -> String {
        if self.text_width(text, px) <= width {
            return String::from(text);
        }
        let mut result = String::new();
        for ch in text.chars() {
            let mut trial = result.clone();
            trial.push(ch);
            trial.push('…');
            if self.text_width(&trial, px) > width {
                result.push('…');
                return result;
            }
            result.push(ch);
        }
        result
    }
    pub fn draw_baseline(
        &self,
        surface: &mut Surface<'_>,
        x: i32,
        baseline: i32,
        px: f32,
        text: &str,
        color: Color,
    ) {
        for g in self.font.layout_line(text, px).0 {
            if let Some(bitmap) = self.rasterize(g.glyph, px) {
                let ox = x + if g.x <= 0. { 0 } else { (g.x + 0.5) as i32 } + bitmap.left;
                surface.blit_glyph(&bitmap, ox, baseline - bitmap.top, color);
            }
        }
    }
    pub fn cached_glyphs(&self) -> usize {
        self.cache.borrow().len()
    }
}
impl Deref for Font {
    type Target = dunit_text::Font;
    fn deref(&self) -> &Self::Target {
        &self.font
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_loader_keeps_valid_candidates_in_order_after_lookup_failures() {
        let sans = include_bytes!("../../../assets/fonts/DejaVuSans.ttf");
        let mono = include_bytes!("../../../assets/fonts/DejaVuSansMono.ttf");
        let sans_font = dunit_text::Font::parse(sans.to_vec()).unwrap();
        let mono_font = dunit_text::Font::parse(mono.to_vec()).unwrap();
        let mut visited = Vec::new();
        let catalog = load_font_catalog_with(
            &["", "missing", "mono", "invalid", "sans"],
            |path| {
                visited.push(String::from(path));
                match path {
                    "mono" => Ok(mono_font.clone()),
                    "sans" => Ok(sans_font.clone()),
                    "invalid" => Font::parse(b"invalid font".to_vec()).map(Font::into_inner),
                    _ => Err(Error(libdunit::ENOENT)),
                }
            },
        )
        .ok()
        .unwrap();
        assert_eq!(visited, ["missing", "mono", "invalid", "sans"]);
        let size = 18.;
        let expected = [(&mono_font, 'i'), (&sans_font, '😀')]
            .into_iter()
            .map(|(face, ch)| {
                face.glyph_metrics(face.glyph_index(ch)).advance as f32 * face.scale_for_px(size)
            })
            .sum::<f32>();
        assert_eq!(catalog.layout_line("i😀", size).unwrap().visual().width, expected);
    }

    #[test]
    fn catalog_loader_bounds_io_and_preserves_no_font_error() {
        let result = load_font_catalog_with(&["x"; MAX_FONT_CATALOG_FACES + 1], |_| {
            panic!("excess candidates must not be read")
        });
        assert_eq!(result.err(), Some(Error(libdunit::E2BIG)));
        let result = load_font_catalog_with(&[""], |_| panic!("empty path must not be read"));
        assert_eq!(result.err(), Some(Error(libdunit::ENOENT)));
        let result = load_font_catalog_with(&["missing", "invalid"], |path| {
            Err(Error(if path == "missing" { libdunit::ENOENT } else { libdunit::EINVAL }))
        });
        assert_eq!(result.err(), Some(Error(libdunit::EINVAL)));
    }
}
