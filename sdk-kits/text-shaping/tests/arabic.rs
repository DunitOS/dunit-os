use dunit_text_shaping::{
    shape_line, Affinity, Caret, Error, ParagraphDirection, MAX_FONT_BYTES, MAX_RUN_BYTES,
    MAX_RUNS, MAX_TEXT_BYTES,
};

fn font() -> Vec<u8> {
    let path = std::env::var_os("DUNIT_SHAPING_TEST_FONT")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../assets/fonts/DejaVuSans.ttf")
        });
    std::fs::read(path).expect("set DUNIT_SHAPING_TEST_FONT to the stock Dunit DejaVu Sans font")
}

#[test]
fn arabic_has_real_ligature_mark_positions_and_safe_caret_edges() {
    let shaped = shape_line(&font(), "سَلَام", ParagraphDirection::Auto).unwrap();
    assert_eq!(shaped.units_per_em(), 2048);
    assert_eq!(shaped.width(), 4206);
    let glyphs: Vec<_> = shaped.glyphs().iter()
        .map(|glyph| (glyph.id, glyph.cluster, glyph.x, glyph.y, glyph.advance)).collect();
    // Independent HarfBuzz 10.2.0 reference on the same bundled font bytes.
    assert_eq!(glyphs, [
        (1390, 0, 0, 0, 1268),
        (1399, 1, 1623, 450, 0),
        (5366, 1, 1268, 0, 1222),
        (1399, 2, 2628, -300, 0),
        (5293, 2, 2490, 0, 1716),
    ]);
    let ranges: Vec<_> = shaped.clusters().iter().map(|cluster| cluster.bytes.clone()).collect();
    assert_eq!(ranges, [10..12, 4..10, 0..4]);
    assert!(shaped.clusters().iter().all(|cluster| cluster.rtl));
    assert_eq!(shaped.caret_x(Caret { byte: 8, affinity: Affinity::Leading }), None);
    assert_eq!(shaped.caret_x(Caret { byte: 2, affinity: Affinity::Trailing }), None);
    let low = shaped.hit(1300);
    let high = shaped.hit(2400);
    assert_eq!(low, Caret { byte: 10, affinity: Affinity::Trailing });
    assert_eq!(high, Caret { byte: 4, affinity: Affinity::Leading });
    assert_eq!(&"سَلَام"[high.byte..low.byte], "لَا");
}

#[test]
fn bidi_preserves_digits_and_two_visual_positions_at_a_shared_byte() {
    let text = "ABC (سَلَام) 42";
    let shaped = shape_line(&font(), text, ParagraphDirection::LeftToRight).unwrap();
    let starts: Vec<_> = shaped.clusters().iter().map(|cluster| cluster.bytes.start).collect();
    assert_eq!(starts, [0, 1, 2, 3, 4, 15, 9, 5, 17, 18, 19, 20]);
    assert_eq!(&text[shaped.clusters()[shaped.clusters().len() - 2].bytes.clone()], "4");
    assert_eq!(&text[shaped.clusters().last().unwrap().bytes.clone()], "2");
    let previous = Caret { byte: 5, affinity: Affinity::Trailing };
    let following = Caret { byte: 5, affinity: Affinity::Leading };
    let left = shaped.caret_x(previous).unwrap();
    let right = shaped.caret_x(following).unwrap();
    assert!(left < right);
    assert_eq!(shaped.hit(left - 1), previous);
    assert_eq!(shaped.hit(right - 1), following);
    let covered: usize = shaped.clusters().iter().map(|cluster| cluster.bytes.len()).sum();
    assert_eq!(covered, text.len());
}

#[test]
fn limits_and_unsupported_samples_fail_closed() {
    let font = font();
    let shape = |value| shape_line(&font, value, ParagraphDirection::Auto);
    let huge = "A".repeat(MAX_TEXT_BYTES + 1);
    let huge_run = "A".repeat(MAX_RUN_BYTES + 1);
    let heavy_runs = "aب".repeat(MAX_RUNS + 1);
    assert_eq!(shape(&huge), Err(Error::TextLimit));
    assert_eq!(shape(&huge_run), Err(Error::RunLimit));
    assert_eq!(shape(&heavy_runs), Err(Error::RunLimit));
    for unsupported in ["a\nb", "a\u{202e}b", "\u{0915}", "😀", "س\u{200d}م"] {
        assert_eq!(shape(unsupported), Err(Error::UnsupportedCharacter));
    }
    assert_eq!(shape_line(&[], "a", ParagraphDirection::Auto), Err(Error::InvalidFont));
    assert_eq!(shape_line(&vec![0; MAX_FONT_BYTES + 1], "a", ParagraphDirection::Auto), Err(Error::FontLimit));
    let empty = shape("").unwrap();
    assert!(empty.glyphs().is_empty());
    assert_eq!(empty.caret_x(empty.hit(0)), Some(0));
}
