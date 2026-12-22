//! Fixed software table scene. With --pixels emit complete LE ARGB buffers
//! in 3/32/128-column order followed by 128-column body-only damage.
use dunit_render::{pack_argb, paint_clipped_with_lists, ListPaint, ListRowPaint, Surface, TablePaint};
use dunit_style::{value::Value, Color, Style};
use dunit_text::Font;
use dunit_ui::{layout, parse, Rect};
use dunit_widgets::selection::ListGeometry;
use std::{hint::black_box, io::{self, Write}, time::Instant};

const W: usize = 640;
const H: usize = 360;
const ROWS: usize = 13;
const ITERATIONS: usize = 24;
const TRIALS: usize = 5;
const SELECTION: Color = Color::rgb(31, 83, 132);

fn fixture(columns: usize) -> ListPaint {
    let widths: Vec<_> = (0..columns).map(|i| 30.75 + (i % 5) as f32 * 4.375).collect();
    let columns_before_view = if columns == 3 { 0 } else { columns / 2 };
    let offset = widths[..columns_before_view].iter().sum::<f32>() + 0.875;
    let header = Rect { x: 7.25, y: 4.75, w: 565.5, h: 22.25 };
    let viewport = Rect { y: header.y + header.h, h: 304.5, ..header };
    ListPaint {
        geometry: ListGeometry { viewport, offset: 0., row_height: 22., count: ROWS },
        focused: true,
        table: Some(TablePaint {
            header, widths, offset,
            columns: (0..columns).map(|c| format!("column {c}")).collect(),
            current_column: columns / 2 + 1,
            sort: Some((columns / 2 + 1, true)),
        }),
        rows: (0..ROWS).map(|index| ListRowPaint {
            tree: None,
            cells: Some((0..columns).map(|c| format!("{index}:{c}")).collect()),
            index,
            text: String::new(),
            selected: index == 4,
            current: index == 4,
            disabled: index == 8,
        }).collect(),
    }
}

fn main() -> io::Result<()> {
    let mut args = std::env::args_os().skip(1);
    let dump = match args.next() {
        None => false,
        Some(arg) if arg == "--pixels" && args.next().is_none() => true,
        _ => return Err(io::Error::other("usage: wide_table_bench [--pixels]")),
    };
    let font = Font::parse(include_bytes!("../../../assets/fonts/DejaVuSans.ttf").to_vec())
        .expect("bundled DejaVu Sans font");
    let tree = parse("Column").expect("fixed DUI root");
    let scene = layout(&tree, W as f32, H as f32);
    let mut style = Style::default();
    style.set("color", Value::Color(Color::rgb(235, 239, 247)));
    style.set("font-size", Value::Number(12.));
    style.set("border-width", Value::Number(1.));
    style.set("border-color", Value::Color(Color::rgb(53, 65, 81)));
    style.set("table-header-background", Value::Color(Color::rgb(32, 54, 74)));
    style.set("table-sort-asc-mark", Value::Keyword("+".into()));
    style.set("list-current-color", Value::Color(Color::rgb(224, 172, 87)));
    style.set("list-selection-background", Value::Color(SELECTION));
    let full = Rect { x: 8.5, y: 5.25, w: 528.75, h: 306.5 };
    let body_only = Rect { y: 42.5, h: 269.25, ..full };
    let mut output = io::BufWriter::new(io::stdout().lock());
    for (name, cols, clip) in [
        ("normal", 3, full),
        ("normal", 32, full),
        ("normal", 128, full),
        ("body-only", 128, body_only),
    ] {
        let list = fixture(cols);
        let mut pixels = vec![0; W * H];
        let paint = |pixels: &mut [u32]| {
            let mut s = Surface::new(pixels, W, H);
            s.clear(Color::rgb(20, 27, 38));
            paint_clipped_with_lists(
                &tree, &scene, &|_| style.clone(), &font, &mut s, clip, &|_| None,
                &|_| None, &|_| None, &|_| None, &|_| Some(black_box(&list)),
            ).expect("fixed table paint");
        };
        paint(&mut pixels);
        // A missing list callback must not time a blank but otherwise valid
        // canvas (nor produce matching empty baseline/candidate dumps).
        assert!(pixels.contains(&pack_argb(SELECTION)), "table body did not paint");
        if dump {
            for p in pixels {
                output.write_all(&p.to_le_bytes())?;
            }
            continue;
        }
        let mut trial = || {
            for _ in 0..ITERATIONS {
                paint(black_box(&mut pixels));
            }
        };
        trial();
        let ns: [u128; TRIALS] = std::array::from_fn(|_| {
            let start = Instant::now();
            trial();
            start.elapsed().as_nanos()
        });
        writeln!(output, "{{\"scene\":\"{name}\",\"columns\":{cols},\"iterations\":{ITERATIONS},\"samples_ns\":{ns:?}}}")?;
    }
    output.flush()
}
