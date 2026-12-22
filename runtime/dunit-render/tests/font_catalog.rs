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
