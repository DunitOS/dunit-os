extern crate alloc;

use alloc::{collections::BTreeSet, sync::Arc, vec::Vec};
use dunit_text::{
    Font, GlyphBitmap, GlyphCache, GlyphId, DEFAULT_GLYPH_CACHE_BYTES,
    DEFAULT_GLYPH_CACHE_ENTRIES,
};

const COUNT: usize = 640;
const SIZE: f32 = 17.;

fn sample(font: &Font) -> Vec<(GlyphId, GlyphBitmap)> {
    let mut seen = BTreeSet::new();
    let glyphs: Vec<_> = (0x21..0x300)
        .chain(0x370..0x530)
        .chain(0x1e00..0x1f00)
        .filter_map(char::from_u32)
        .map(|c| font.glyph_index(c))
        .filter(|&id| id.0 != 0 && seen.insert(id))
        .filter_map(|id| font.rasterize(id, SIZE).map(|bitmap| (id, bitmap)))
        .take(COUNT)
        .collect();
    assert_eq!(glyphs.len(), COUNT);
    glyphs
}

fn verify(
    cache: &mut GlyphCache,
    font: &Font,
    sample: &(GlyphId, GlyphBitmap),
) -> Arc<GlyphBitmap> {
    let (id, expected) = sample;
    let actual = cache.rasterize(font, *id, SIZE).expect("cache lost a real glyph");
    assert_eq!(
        (actual.width, actual.height, actual.left, actual.top),
        (expected.width, expected.height, expected.left, expected.top),
        "glyph {id:?}: placement mismatch",
    );
    assert!(actual.coverage == expected.coverage, "glyph {id:?}: coverage mismatch");
    assert!(cache.len() <= DEFAULT_GLYPH_CACHE_ENTRIES);
    assert!(cache.coverage_bytes() <= DEFAULT_GLYPH_CACHE_BYTES);
    actual
}

#[dunit::main]
fn main() -> dunit::Result<()> {
    let bytes = dunit::fs::read("/assets/fonts/DejaVuSans.ttf")?;
    let font = Font::parse(bytes).expect("bundled font could not be parsed");
    let glyphs = sample(&font);
    let mut cache = GlyphCache::default();
    let hot = verify(&mut cache, &font, &glyphs[0]);
    let oldest_untouched = verify(&mut cache, &font, &glyphs[1]);

    let capacity = DEFAULT_GLYPH_CACHE_ENTRIES;
    assert!((3..COUNT).contains(&capacity));
    for glyph in &glyphs[2..capacity] {
        verify(&mut cache, &font, glyph);
    }
    assert_eq!(cache.len(), capacity, "fixture did not fill the entry budget");
    assert!(Arc::ptr_eq(&hot, &verify(&mut cache, &font, &glyphs[0])));
    for glyph in &glyphs[capacity..] {
        verify(&mut cache, &font, glyph);
    }
    assert!(Arc::ptr_eq(&hot, &verify(&mut cache, &font, &glyphs[0])));
    assert!(!Arc::ptr_eq(
        &oldest_untouched,
        &verify(&mut cache, &font, &glyphs[1]),
    ));

    // Compare every glyph again after eviction and refill, without relying
    // on a checksum to detect different bytes.
    for glyph in &glyphs {
        verify(&mut cache, &font, glyph);
    }
    dunit::println!("[GLYPH-PRESSURE] exact 640 masks; LRU and budgets OK")?;
    Ok(())
}
