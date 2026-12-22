use dunit_text_shaping::{
    shape_line, wrap_paragraph, wrap_with_fallback, Affinity, Caret, Error,
    ParagraphDirection, SelectionSpan, VisualCaret, WrapError, WrapFont,
    MAX_WRAP_ROWS, MAX_WRAP_TEXT_BYTES,
};

fn fonts() -> (Vec<u8>, Vec<u8>) {
    let path = std::env::var_os("DUNIT_SHAPING_TEST_FONT").map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                        .join("../../assets/fonts/DejaVuSans.ttf"));
    (std::fs::read(&path).unwrap(), std::fs::read(path.with_file_name("DejaVuSansMono.ttf")).unwrap())
}

fn leading(byte: usize) -> Caret {
    Caret { byte, affinity: Affinity::Leading }
}
fn trailing(byte: usize) -> Caret {
    Caret { byte, affinity: Affinity::Trailing }
}

#[test]
fn actual_shaped_rows_map_bidi_and_soft_break_affinities() {
    let (font, _) = fonts();
    let text = "ABC (سَلَام) 42 Z";
    let dir = ParagraphDirection::Auto;
    let width = shape_line(&font, "(سَلَام) ", ParagraphDirection::LeftToRight).unwrap().width();
    let result = wrap_paragraph(&font, text, dir, width).unwrap();
    let rows = result.rows();
    assert_eq!(rows.iter().map(|r| r.bytes()).collect::<Vec<_>>(), [0..4, 4..19, 19..23]);
    assert!(rows.iter().all(|r| r.line().width() <= width));
    let middle = rows[1].line();
    assert_eq!(middle.clusters().iter().map(|c| c.bytes.start).collect::<Vec<_>>(),
               [4, 15, 9, 5, 17, 18]);
    assert_eq!(
        middle.glyphs().iter().filter(|g| middle.clusters()[g.cluster].rtl)
            .map(|g| (g.id, g.y, g.advance)).collect::<Vec<_>>(),
        [(1390, 0, 1268), (1399, 450, 0), (5366, 0, 1222), (1399, -300, 0), (5293, 0, 1716)]
    );
    let previous = VisualCaret { row: 0, x: rows[0].line().width() };
    let following = VisualCaret { row: 1, x: 0 };
    assert_eq!(result.caret_position(trailing(4)), Some(previous));
    assert_eq!(result.caret_position(leading(4)), Some(following));
    assert_eq!(result.hit(previous.row, previous.x), Some(trailing(4)));
    assert_eq!(result.hit(following.row, following.x), Some(leading(4)));
    let before_arabic = result.caret_position(trailing(5)).unwrap();
    let after_transition = result.caret_position(leading(5)).unwrap();
    assert_eq!((before_arabic.row, after_transition.row), (1, 1));
    assert!(before_arabic.x < after_transition.x);
    assert_eq!(result.hit(1, before_arabic.x - 1), Some(trailing(5)));
    assert_eq!(result.hit(1, after_transition.x - 1), Some(leading(5)));
    assert!(result.hit(3, 0).is_none());
}

#[test]
fn selection_uses_whole_clusters_and_disjoint_bidi_intervals() {
    let (font, _) = fonts();
    let text = "ABC (سَلَام) 42 Z";
    let dir = ParagraphDirection::LeftToRight;
    let width = shape_line(&font, "(سَلَام) ", dir).unwrap().width();
    let result = wrap_paragraph(&font, text, dir, width).unwrap();
    let partial = [SelectionSpan { row: 1, x: 0..799 }, SelectionSpan { row: 1, x: 3289..5005 }];
    assert_eq!(result.selection(leading(4), trailing(9)).unwrap(), partial);
    assert_eq!(result.selection(trailing(9), leading(4)).unwrap(), partial);
    assert_eq!(result.selection(leading(11), trailing(15)), Err(WrapError::SelectionBoundary));
    let selected_ligature = result.selection(leading(9), trailing(15)).unwrap();
    assert_eq!(selected_ligature, [SelectionSpan { row: 1, x: 2067..3289 }]);
    assert_eq!(&text[9..15], "لَا");
    let all = result.selection(leading(0), trailing(text.len())).unwrap();
    assert_eq!(all, result.rows().iter().enumerate().map(|(row, r)|
        SelectionSpan { row, x: 0..r.line().width() }).collect::<Vec<_>>());
    assert!(result.selection(trailing(4), leading(4)).unwrap().is_empty());
}

#[test]
fn stock_font_fallback_keeps_the_whole_layout_on_one_face() {
    let (sans, mono) = fonts();
    let text = "A بٮ سَلَام 42";
    let dir = ParagraphDirection::LeftToRight;
    let width = 6200;
    assert_eq!(shape_line(&mono, "بٮ", dir), Err(Error::MissingGlyph));
    assert!(shape_line(&sans, "بٮ", dir).is_ok());
    let faces = [WrapFont { bytes: &mono, width }, WrapFont { bytes: &sans, width }];
    let (index, selected) = wrap_with_fallback(&faces, text, dir).unwrap();
    assert_eq!(index, 1);
    assert!(selected.rows().len() > 1);
    assert_eq!(selected, wrap_paragraph(&sans, text, dir, width).unwrap());
    assert!(selected.rows().iter().any(|r| r.line().glyphs().iter().any(|g| g.id == 5366)));
    let (index, covered) = wrap_with_fallback(&faces, "abc", dir).unwrap();
    assert_eq!(index, 0);
    assert_eq!(covered, wrap_paragraph(&mono, "abc", dir, width).unwrap());
    let invalid = [WrapFont { bytes: &[], width }, WrapFont { bytes: &sans, width }];
    assert_eq!(wrap_with_fallback(&invalid, text, dir), Err(WrapError::Shape(Error::InvalidFont)));
    assert_eq!(wrap_with_fallback(&[], text, dir), Err(WrapError::FaceLimit));
}

#[test]
fn explicit_wrap_limits_never_split_an_overwide_joined_word() {
    let (font, _) = fonts();
    let dir = ParagraphDirection::Auto;
    let joined = "سَلَام";
    let width = shape_line(&font, joined, dir).unwrap().width();
    assert_eq!(wrap_paragraph(&font, joined, dir, width - 1), Err(WrapError::Unbreakable));
    assert_eq!(wrap_paragraph(&font, joined, dir, 0), Err(WrapError::Width));
    assert_eq!(wrap_paragraph(&font, &"A".repeat(MAX_WRAP_TEXT_BYTES + 1), dir, width),
               Err(WrapError::TextLimit));
    let word_width = shape_line(&font, "A ", dir).unwrap().width();
    assert_eq!(wrap_paragraph(&font, &"A ".repeat(65), dir, word_width), Err(WrapError::BreakLimit));
    assert_eq!(wrap_paragraph(&font, &"A ".repeat(MAX_WRAP_ROWS + 1), dir, word_width), Err(WrapError::RowLimit));
    assert_eq!(wrap_paragraph(&font, "A\u{202e}B", dir, width), Err(WrapError::Shape(Error::UnsupportedCharacter)));
    let empty = wrap_paragraph(&font, "", dir, 10).unwrap();
    assert_eq!(empty.rows()[0].bytes(), 0..0);
    assert_eq!(empty.hit(0, 1), Some(leading(0)));
}

#[test]
fn rtl_row_trailing_space_is_resolved_and_reordered_for_that_row() {
    let (font, _) = fonts();
    let dir = ParagraphDirection::RightToLeft;
    let text = "سَلَام (ABC Z) سَلَام";
    let width = shape_line(&font, "سَلَام (ABC ", dir).unwrap().width();
    let whole = shape_line(&font, text, dir).unwrap();
    let result = wrap_paragraph(&font, text, dir, width).unwrap();
    assert_eq!(result.rows().iter().map(|r| r.bytes()).collect::<Vec<_>>(), [0..18, 18..33]);
    // The full paragraph's intervening space is LTR with ABC/Z. At the
    // wrap boundary it is trailing, so L1 resolves it to paragraph RTL.
    let before = whole.clusters().iter().filter(|c| c.bytes.end <= 18)
        .map(|c| (c.bytes.start, c.rtl)).collect::<Vec<_>>();
    let wrapped = result.rows()[0].line().clusters().iter()
        .map(|c| (c.bytes.start, c.rtl)).collect::<Vec<_>>();
    assert_eq!(before, [(14, false), (15, false), (16, false), (17, false), (13, true),
                        (12, true), (10, true), (4, true), (0, true)]);
    assert_eq!(wrapped, [(17, true), (14, false), (15, false), (16, false), (13, true),
                         (12, true), (10, true), (4, true), (0, true)]);
}
