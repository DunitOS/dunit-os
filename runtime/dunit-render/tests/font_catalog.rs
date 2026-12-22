use dunit_render::{FontCatalog, Surface, MAX_FONT_CATALOG_FACES};
use dunit_style::Color;
use dunit_text::{Font, GlyphId};
use dunit_ui::Rect;
use dunit_widgets::{TextEditor, MAX_INPUT_BYTES};

fn fonts() -> (Font, Font) {
    (
        Font::parse(include_bytes!("../../../assets/fonts/DejaVuSansMono.ttf").to_vec()).unwrap(),
        Font::parse(include_bytes!("../../../assets/fonts/DejaVuSans.ttf").to_vec()).unwrap(),
    )
}

fn advance(font: &Font, glyph: GlyphId, px: f32) -> f32 {
    font.glyph_metrics(glyph).advance as f32 * font.scale_for_px(px)
}

#[test]
fn catalog_keeps_whole_graphemes_on_one_face_and_draws_the_expected_masks() {
    let (mono, sans) = fonts();
    let combining = '\u{0342}';
    let emoji = '😀';
    let missing = '🫠';
    let unsupported_mark = '\u{1ab0}';
    for ch in [combining, emoji] {
        assert_eq!(mono.glyph_index(ch), GlyphId(0));
        assert_ne!(sans.glyph_index(ch), GlyphId(0));
    }
    for ch in [missing, unsupported_mark] {
        assert_eq!(mono.glyph_index(ch), GlyphId(0));
        assert_eq!(sans.glyph_index(ch), GlyphId(0));
    }
    assert_ne!(mono.glyph_index('Б'), GlyphId(0));
    assert_ne!(mono.glyph_index('e'), GlyphId(0));

    let catalog = FontCatalog::from_faces(vec![mono.clone(), sans.clone()]).unwrap();
    let sample = "Бe\u{0342}😀😀\u{1ab0}🫠";
    let size = 21.;
    let line = catalog.layout_line(sample, size).unwrap();
    let expected_glyphs = [
        (&mono, mono.glyph_index('Б')),
        (&sans, sans.glyph_index('e')),
        (&sans, sans.glyph_index(combining)),
        (&sans, sans.glyph_index(emoji)),
        // No face covers the second emoji with its attached mark. Do not
        // partially draw this grapheme from Sans and partially from Mono.
        (&mono, GlyphId(0)),
        (&mono, GlyphId(0)),
        (&mono, GlyphId(0)),
    ];
    let (width, height, stride) = (145, 46, 151);
    let clip = Rect { x: 4., y: 7., w: 121., h: 31. };
    let ink = Color::rgb(215, 83, 105);
    let mut actual = vec![0xff203044; stride * height];
    let mut expected = actual.clone();
    let mut expected_x = 0.;
    let mut expected_surface = Surface::new(&mut expected, width, height);
    expected_surface.stride = stride;
    expected_surface.with_clip(clip, |surface| {
        for (face, glyph) in expected_glyphs {
            if let Some(bitmap) = face.rasterize(glyph, size) {
                surface.blit_glyph(
                    &bitmap,
                    6 + (expected_x + 0.5) as i32 + bitmap.left,
                    29 - bitmap.top,
                    ink,
                );
            }
            expected_x += advance(face, glyph, size);
        }
    });
    let mut actual_surface = Surface::new(&mut actual, width, height);
    actual_surface.stride = stride;
    actual_surface.with_clip(clip, |surface| line.draw_baseline(surface, 6, 29, ink));
    assert_eq!(line.visual().width, expected_x);
    assert_eq!(actual, expected);
    assert!(actual.iter().any(|&pixel| pixel != 0xff203044));
    assert!(actual.chunks_exact(stride).all(|row| row[width..].iter().all(|&pixel| pixel == 0xff203044)));
}

#[test]
fn caret_and_editor_selection_respect_fallback_grapheme_boundaries() {
    let (mono, sans) = fonts();
    let catalog = FontCatalog::from_faces(vec![mono, sans]).unwrap();
    let sample = "Бe\u{0342}😀Я";
    let start = 'Б'.len_utf8();
    let end = start + "e\u{0342}".len();
    let line = catalog.layout_line(sample, 21.).unwrap();
    let visual = line.visual();
    let x0 = visual.x(start);
    let x1 = visual.x(end);
    assert!(x1 > x0);
    // Offset 1 within this cluster lands between the base and combining mark.
    assert_eq!(visual.x(start + 1), x0);
    assert_eq!(visual.hit(x0 + (x1 - x0) * 0.25).index, start);
    assert_eq!(visual.hit(x0 + (x1 - x0) * 0.75).index, end);
    let mut editor = TextEditor::new(sample);
    editor.place(visual.hit(x0 + (x1 - x0) * 0.25).index, false);
    editor.place(visual.hit(x0 + (x1 - x0) * 0.75).index, true);
    assert_eq!(&sample[editor.selection()], "e\u{0342}");
    assert_eq!(visual.x(editor.selection().start), x0);
    assert_eq!(visual.x(editor.selection().end), x1);
}

#[test]
fn explicit_face_order_controls_primary_advance_and_input_is_bounded() {
    let (mono, sans) = fonts();
    let size = 21.;
    let from_mono = advance(&mono, mono.glyph_index('i'), size);
    let from_sans = advance(&sans, sans.glyph_index('i'), size);
    assert_ne!(from_mono, from_sans);
    assert!(FontCatalog::from_faces(Vec::new()).is_none());
    assert!(FontCatalog::from_faces(vec![mono.clone(); MAX_FONT_CATALOG_FACES + 1]).is_none());
    let mono_first = FontCatalog::from_faces(vec![mono.clone(), sans.clone()]).unwrap();
    let sans_first = FontCatalog::from_faces(vec![sans, mono]).unwrap();
    assert_eq!(mono_first.layout_line("i", size).unwrap().visual().width, from_mono);
    assert_eq!(sans_first.layout_line("i", size).unwrap().visual().width, from_sans);
    assert_eq!(sans_first.layout_line("", size).unwrap().visual().end, 0);
    assert!(sans_first.layout_line("new\nline", size).is_none());
    assert!(sans_first.layout_line("i", f32::NAN).is_none());
    assert!(sans_first.layout_line("i", 0.).is_none());
    assert!(sans_first.layout_line(&"a".repeat(MAX_INPUT_BYTES + 1), size).is_none());
}

#[test]
fn wrapped_fallback_geometry_and_pixels_match_individually_resolved_faces() {
    use dunit_render::CaretAffinity;

    let (mono, sans) = fonts();
    let catalog = FontCatalog::from_faces(vec![mono.clone(), sans.clone()]).unwrap();
    let text = "i e\u{0342}😀\n\nЯ\n";
    let size = 21.;
    let wrap = mono.layout_line("i ", size).1;
    let layout = catalog.layout_wrapped(text, size, wrap).unwrap();
    let visual = layout.visual();
    let expected = ["i ", "e\u{0342}", "😀", "", "Я", ""];
    assert_eq!(
        visual.lines.iter().map(|row| &text[row.start..row.end]).collect::<Vec<_>>(),
        expected
    );
    assert_eq!(
        visual.lines.iter().map(|row| row.soft_break).collect::<Vec<_>>(),
        [true, true, false, false, false, false]
    );
    let upstream = visual.hit(0, wrap);
    let downstream = visual.hit(1, 0.);
    assert_eq!(upstream.index, downstream.index);
    assert_eq!(upstream.affinity, CaretAffinity::Upstream);
    assert_eq!(downstream.affinity, CaretAffinity::Downstream);
    assert_eq!(visual.position(upstream), (wrap, 0));
    assert_eq!(visual.position(downstream), (0., 1));
    let cluster = &visual.lines[1];
    assert_eq!(cluster.x(cluster.start + 1), 0.);
    let mut editor = TextEditor::new_multiline(text);
    editor.place(visual.hit(1, 0.).index, false);
    editor.place(visual.hit(1, cluster.width).index, true);
    assert_eq!(&text[editor.selection()], "e\u{0342}");

    let (w, h) = (82, 155);
    let ink = Color::rgb(20, 90, 177);
    let mut pixels = vec![0xffaabbcc; w * h];
    let mut reference = pixels.clone();
    let mut actual_surface = Surface::new(&mut pixels, w, h);
    let mut expected_surface = Surface::new(&mut reference, w, h);
    for (row, value) in expected.iter().enumerate() {
        let baseline = 22 + 24 * row as i32;
        let font = if row == 1 || row == 2 { &sans } else { &mono };
        let (glyphs, advance) = font.layout_line(value, size);
        assert_eq!(visual.lines[row].width, advance);
        assert!(layout.draw_row_baseline(row, &mut actual_surface, 7, baseline, ink));
        for glyph in glyphs {
            if let Some(bitmap) = font.rasterize(glyph.glyph, size) {
                expected_surface.blit_glyph(
                    &bitmap, 7 + (glyph.x + 0.5) as i32 + bitmap.left, baseline - bitmap.top, ink,
                );
            }
        }
    }
    assert!(!layout.draw_row_baseline(expected.len(), &mut actual_surface, 7, 29, ink));
    assert_eq!(pixels, reference);
    assert!(pixels.iter().any(|pixel| *pixel != 0xffaabbcc));
}

#[test]
fn wrapped_fallback_preserves_hard_breaks_and_wide_graphemes() {
    let (mono, sans) = fonts();
    let catalog = FontCatalog::from_faces(vec![mono, sans]).unwrap();
    let sample = "😀e\u{0342}\n";
    let narrow = catalog.layout_wrapped(sample, 21., 0.).unwrap();
    let rows = &narrow.visual().lines;
    assert_eq!(rows.iter().map(|r| &sample[r.start..r.end]).collect::<Vec<_>>(),
               ["😀", "e\u{0342}", ""]);
    assert!(rows[0].width > 0. && rows[0].soft_break);
    assert!(rows[1].width > 0. && !rows[1].soft_break);
    let wide = catalog.layout_wrapped(sample, 21., 1000.).unwrap();
    assert_eq!(wide.visual().lines.iter().map(|r| &sample[r.start..r.end]).collect::<Vec<_>>(),
               ["😀e\u{0342}", ""]);
    let empty = catalog.layout_wrapped("", 21., 1.).unwrap();
    assert_eq!(empty.visual().lines[0].start, empty.visual().lines[0].end);
    assert!(catalog.layout_wrapped("x\ry", 21., 5.).is_none());
    assert!(catalog.layout_wrapped("x", 21., f32::INFINITY).is_none());
    assert!(catalog.layout_wrapped("x", f32::NAN, 4.).is_none());
    assert!(catalog.layout_wrapped("x", 21., -1.).is_none());
    assert!(catalog.layout_wrapped(&"x".repeat(MAX_INPUT_BYTES + 1), 21., 4.).is_none());
}
