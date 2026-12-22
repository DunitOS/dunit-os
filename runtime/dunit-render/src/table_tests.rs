use super::*;
use alloc::{format, vec, vec::Vec};
use dunit_style::{value::Value, Color};

fn scalar(
    table: &TablePaint,
    viewport: Rect,
    count: usize,
) -> impl Iterator<Item = (usize, Rect)> + '_ {
    (0..count).filter_map(move |i| {
        dunit_widgets::table::column_rect(viewport, &table.widths, table.offset, i)
            .map(|rect| (i, rect))
    })
}

fn bitwise_rects(rects: impl Iterator<Item = (usize, Rect)>) -> Vec<(usize, [u32; 4])> {
    rects.map(|(i, r)| (i, [r.x, r.y, r.w, r.h].map(f32::to_bits))).collect()
}

fn fixture(count: usize) -> TablePaint {
    TablePaint {
        header: Rect { x: 7.25, y: 3.75, w: 231.5, h: 16.25 },
        columns: (0..count).map(|i| format!("column {i}")).collect(),
        widths: (0..count).map(|i| 24.5 + (i % 5) as f32 * 4.375).collect(),
        offset: 0.,
        current_column: count / 2,
        sort: Some((count / 2, true)),
    }
}

#[test]
fn table_prefix_matches_scalar_for_3_32_and_128_columns() {
    for count in [3, 32, 128] {
        let mut table = fixture(count);
        for offset in [
            -0.0,
            1.375,
            table.widths[..count / 2].iter().sum::<f32>() + 0.75,
            table.widths.iter().sum::<f32>() + 4.,
        ] {
            table.offset = offset;
            for x in [-0.0, -9.625, table.header.x] {
                let viewport = Rect { x, ..table.header };
                for limit in [0, 1, count - 1, count, count + 2] {
                    assert_eq!(
                        bitwise_rects(table.column_rects(viewport, limit)),
                        bitwise_rects(scalar(&table, viewport, limit)),
                        "count={count} offset={offset:?} x={x:?} limit={limit}",
                    );
                }
            }
        }
    }
}

#[test]
fn table_prefix_keeps_invalid_and_overflow_geometry_rules() {
    let mut table = fixture(3);
    let viewport = Rect { x: -0.0, ..table.header };
    for bad in [0.0, -0.0, -1.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        table.widths[2] = bad;
        assert_eq!(
            bitwise_rects(table.column_rects(viewport, 1)),
            bitwise_rects(scalar(&table, viewport, 1)),
        );
        assert_eq!(table.column_rects(viewport, 1).count(), 0);
    }
    table.widths = vec![f32::from_bits(1), f32::MAX, f32::MAX, 1.0];
    for offset in [0.0, f32::MAX, -1.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        table.offset = offset;
        for x in [-0.0, -f32::MAX, f32::MAX, f32::NAN] {
            let r = Rect { x, ..viewport };
            assert_eq!(
                bitwise_rects(table.column_rects(r, 6)),
                bitwise_rects(scalar(&table, r, 6)),
            );
        }
    }
}

const WIDTH: usize = 256;
const HEIGHT: usize = 96;
const STRIDE: usize = WIDTH + 7;

fn font() -> Font {
    let bytes = include_bytes!("../../../assets/fonts/DejaVuSans.ttf");
    Font::parse(bytes.to_vec()).expect("bundled DejaVu Sans font")
}

fn paint_table(
    table: &TablePaint,
    outer: Rect,
    inner: Rect,
    rows: &[Vec<String>],
    font: &Font,
    pixels: &mut [u32],
    reference: bool,
) {
    let mut style = Style::default();
    style.set("color", Value::Color(Color::rgb(245, 232, 205)));
    style.set("font-size", Value::Number(12.));
    style.set("border-width", Value::Number(1.25));
    style.set("border-color", Value::Color(Color::rgba(30, 70, 210, 170)));
    style.set("table-header-background", Value::Color(Color::rgba(12, 144, 82, 199)));
    style.set("table-sort-asc-mark", Value::Keyword("+".into()));
    style.set("table-sort-desc-mark", Value::Keyword("-".into()));
    style.set("list-current-color", Value::Color(Color::rgba(220, 30, 15, 170)));
    let mut surface = Surface::new(pixels, WIDTH, HEIGHT);
    surface.stride = STRIDE;
    surface.with_clip(outer, |s| {
        s.with_clip(inner, |s| {
            if reference {
                table.paint_header(&style, font, s, || {
                    scalar(table, table.header, table.columns.len())
                });
            } else {
                table.header(&style, font, s);
            }
            let body = Rect { y: table.header.y + table.header.h, h: 58.5, ..table.header };
            s.with_clip(body, |s| {
                for (i, cells) in rows.iter().enumerate() {
                    let rect = Rect { y: body.y + i as f32 * 17.625, h: 17.625, ..body };
                    if reference {
                        table.paint_row(
                            rect, cells, &style, font, s, i == 1, scalar(table, rect, cells.len()),
                        );
                    } else {
                        table.row(rect, cells, &style, font, s, i == 1);
                    }
                }
            });
        });
    });
}

#[test]
fn table_header_does_not_visit_columns_outside_the_damage_clip() {
    let table = fixture(128);
    let calls = core::cell::Cell::new(0);
    let columns = || {
        calls.set(calls.get() + 1);
        table.column_rects(table.header, table.columns.len())
    };
    let f = font();
    let style = Style::default();
    let mut pixels = vec![0; WIDTH * HEIGHT];
    let mut surface = Surface::new(&mut pixels, WIDTH, HEIGHT);
    let body = Rect { y: 29., h: 48., ..table.header };
    surface.with_clip(body, |surface| {
        table.paint_header(&style, &f, surface, &columns);
    });
    assert_eq!(calls.get(), 0, "body-only damage must skip header geometry");
    assert!(surface.pixels.iter().all(|&pixel| pixel == 0));
    table.paint_header(&style, &f, &mut surface, columns);
    assert_eq!(calls.get(), 1, "visible header must iterate its geometry");
}

#[test]
fn table_prefix_matches_full_scalar_argb_with_clips_and_short_rows() {
    let f = font();
    let original: Vec<_> = (0..(STRIDE * HEIGHT) as u32)
        .map(|n| n.wrapping_mul(0x5d1b_82e7) ^ 0x8100_0000)
        .collect();
    let outer = Rect { x: 5.5, y: 1.75, w: 212.25, h: 90.5 };
    let inner = Rect { x: 15.375, y: 7.75, w: 183.5, h: 52.125 };
    for count in [3, 32, 128] {
        let mut table = fixture(count);
        // Keep a later width without a header label, and rows with fewer/more
        // cells. A short iteration may never conceal an invalid later width.
        table.columns.pop();
        let make_row = |size| (0..size).map(|i| format!("Å{i}")).collect();
        let rows = [make_row(count - 1), make_row(count), make_row(count + 1)];
        let middle = table.widths[..count / 2].iter().sum::<f32>();
        let end = table.widths.iter().sum::<f32>() - 95.;
        let last_width = table.widths[count - 1];
        for (scene, offset, clip, invalid_width, sort_ascending) in [
            ("left", 0.875, inner, false, true),
            ("middle", middle + 2.375, inner, false, false),
            ("body-only", middle + 2.375, Rect { y: 29., ..inner }, false, false),
            ("right", end.max(0.), inner, false, true),
            ("empty", 0., Rect { w: 0., ..inner }, false, true),
            ("invalid-tail", 0., inner, true, true),
        ] {
            table.offset = offset;
            table.sort = Some((count / 2, sort_ascending));
            table.widths[count - 1] = if invalid_width { f32::NAN } else { last_width };
            let mut reference = original.clone();
            let mut actual = original.clone();
            paint_table(&table, outer, clip, &rows, &f, &mut reference, true);
            paint_table(&table, outer, clip, &rows, &f, &mut actual, false);
            assert!(reference == actual, "full ARGB differs: count={count} scene={scene}");
            if scene == "empty" {
                assert!(actual == original);
            } else {
                assert!(actual != original, "scene did not paint: {scene}");
            }
            for (row, old) in actual.chunks_exact(STRIDE).zip(original.chunks_exact(STRIDE)) {
                assert_eq!(&row[WIDTH..], &old[WIDTH..], "stride padding changed");
            }
        }
    }
}
