//! Portable bounded lookup for an explicitly enumerated directory snapshot.
//! The caller supplies file access; there is no ambient search or I/O here.

use alloc::{string::String, vec::Vec};

use crate::Font;

pub const MAX_LOOKUP_ENTRIES: usize = 64;
pub const MAX_LOOKUP_FACES: usize = 8;
pub const MAX_LOOKUP_LEAF_BYTES: usize = 64;
pub const MAX_LOOKUP_FILE_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_LOOKUP_TOTAL_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_LOOKUP_QUERY_BYTES: usize = 256;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LookupEntry<'a> {
    pub name: &'a str,
    pub is_file: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LookupError {
    EntryLimit,
    CandidateLimit,
    InvalidLeaf,
    DuplicateLeaf,
    ByteLimit,
    NoFaces,
    InvalidQuery,
    QueryLimit,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FontReadError {
    Unavailable,
    TooLarge,
}

pub struct LookupFace {
    name: String,
    aliases: Vec<String>,
    font: Font,
}

impl LookupFace {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn font(&self) -> &Font {
        &self.font
    }
}

pub struct FontLookup {
    faces: Vec<LookupFace>,
}

impl FontLookup {
    /// Pass a complete, nonrecursive listing of one caller-selected directory.
    /// The reader receives only validated single-component names and the file
    /// size budget. It must enforce that limit before allocating. Malformed or
    /// unavailable fonts are skipped; snapshot/size violations fail closed.
    pub fn discover(
        entries: &[LookupEntry<'_>],
        mut read: impl FnMut(&str, usize) -> Result<Vec<u8>, FontReadError>,
    ) -> Result<Self, LookupError> {
        if entries.len() > MAX_LOOKUP_ENTRIES {
            return Err(LookupError::EntryLimit);
        }
        let mut candidates = Vec::new();
        let mut seen_names = Vec::new();
        for entry in entries.iter().filter(|e| is_ttf(e.name)) {
            if !valid_leaf(entry.name) {
                return Err(LookupError::InvalidLeaf);
            }
            if seen_names.contains(&entry.name) {
                return Err(LookupError::DuplicateLeaf);
            }
            seen_names.push(entry.name);
            if !entry.is_file {
                continue;
            }
            if candidates.len() == MAX_LOOKUP_FACES {
                return Err(LookupError::CandidateLimit);
            }
            candidates.push(entry.name);
        }
        candidates.sort_unstable();

        let mut faces: Vec<LookupFace> = Vec::new();
        let mut remaining = MAX_LOOKUP_TOTAL_BYTES;
        for name in candidates {
            let limit = remaining.min(MAX_LOOKUP_FILE_BYTES);
            if limit == 0 {
                return Err(LookupError::ByteLimit);
            }
            let bytes = match read(name, limit) {
                Ok(data) => data,
                Err(FontReadError::Unavailable) => continue,
                Err(FontReadError::TooLarge) => return Err(LookupError::ByteLimit),
            };
            remaining = remaining.checked_sub(bytes.len()).ok_or(LookupError::ByteLimit)?;
            if bytes.len() > limit {
                return Err(LookupError::ByteLimit);
            }
            if let Some(face) = faces.iter_mut().find(|f| f.font.source_bytes() == bytes.as_slice()) {
                face.aliases.push(name.into());
                continue;
            }
            if let Ok(font) = Font::parse(bytes) {
                if font.units_per_em() != 0 && font.num_glyphs() > 1 {
                    faces.push(LookupFace { name: name.into(), aliases: Vec::new(), font });
                }
            }
        }
        if faces.is_empty() {
            return Err(LookupError::NoFaces);
        }
        Ok(Self { faces })
    }

    /// Unique faces by ascending UTF-8 canonical filename; byte-identical
    /// aliases still match preference but do not add another face.
    pub fn faces(&self) -> &[LookupFace] {
        &self.faces
    }

    /// Choose the exact preferred filename if it covers every scalar;
    /// otherwise choose the first such face in filename order. No partial
    /// match, .notdef, shaping, style name matching or emoji sequence claim.
    pub fn select_for_scalars(
        &self,
        text: &str,
        preferred: Option<&str>,
    ) -> Result<Option<&LookupFace>, LookupError> {
        if text.len() > MAX_LOOKUP_QUERY_BYTES {
            return Err(LookupError::QueryLimit);
        }
        if text.is_empty() || !text.chars().all(valid_scalar) {
            return Err(LookupError::InvalidQuery);
        }
        let covered = |face: &&LookupFace| text.chars().all(|ch| {
            let glyph = face.font.glyph_index(ch).0;
            glyph != 0 && glyph < face.font.num_glyphs()
        });
        let explicit = preferred
            .and_then(|name| self.faces.iter()
                .find(|f| f.name == name || f.aliases.iter().any(|alias| alias == name)))
            .filter(covered);
        Ok(explicit.or_else(|| self.faces.iter().find(covered)))
    }
}

fn is_ttf(name: &str) -> bool {
    name.as_bytes().get(name.len().saturating_sub(4)..)
        .is_some_and(|suffix| suffix.eq_ignore_ascii_case(b".ttf"))
}

fn valid_leaf(name: &str) -> bool {
    name.len() <= MAX_LOOKUP_LEAF_BYTES && !name.is_empty() && name != "." && name != ".."
        && !name.chars().any(|ch| ch.is_control() || matches!(ch, '/' | '\\' | ':'))
}

fn valid_scalar(ch: char) -> bool {
    // Variation selectors, join controls and emoji tag sequences are not
    // scalar-coverage requests. Do not equate cmap records with substitution.
    !ch.is_control() && !matches!(ch, '\u{200c}' | '\u{200d}'
        | '\u{180b}'..='\u{180d}' | '\u{180f}' | '\u{fe00}'..='\u{fe0f}' | '\u{e0000}'..='\u{e007f}' | '\u{e0100}'..='\u{e01ef}')
}
