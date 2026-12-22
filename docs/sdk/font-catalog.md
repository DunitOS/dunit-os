# Canvas font catalog

Domain-specific native canvases can opt into an ordered TrueType font catalog
without changing the desktop appearance profile or the default SDK text fields.
Load explicit paths through the existing bounded native file reader:

```rust
use dunit::canvas::load_font_catalog;

let catalog = load_font_catalog(&[
    "/assets/fonts/DejaVuSansMono.ttf",
    "/assets/fonts/DejaVuSans.ttf",
])?;
let line = catalog.layout_line("Б e\u{0342} 😀", 21.).ok_or(dunit::Error(dunit::errno::EINVAL))?;
let width = line.visual().width;
let caret = line.visual().hit(local_x).index;
let selection_start = line.visual().x(selection.start);
let selection_end = line.visual().x(selection.end);
line.draw_baseline(&mut surface, left, baseline, ink);
```

The catalog loads at most eight nonempty candidates, each at most 4 MiB, and
skips unreadable or parser-rejected files. It does not scan directories. Reuse
the catalog across frames to retain separate bounded coverage caches per face.
Host adapters can build the same catalog from already-parsed TrueType faces
with `FontCatalog::from_faces`.

An extended grapheme uses the first face that covers every scalar. If none
does, the primary face is used for the whole grapheme and its missing glyphs
become `.notdef`. Drawing and hit testing use the same positions and UTF-8 byte
boundaries. Selection can use the existing `TextEditor` and map its offsets with
`VisualLine::x`. `layout_line` handles a single logical left-to-right line.

For a wrapped canvas value, use `catalog.layout_wrapped(text, px, width)`.
Its `visual()` map and `draw_row_baseline` share the resolved fallback
advances. Explicit LF boundaries, empty rows and trailing blank rows are
preserved. The common text wrapping policy prefers whitespace boundaries
and keeps an oversized grapheme intact on a row by itself. A soft break
has two positions at the same UTF-8 byte offset: the end of one row and
the start of the next. Use the complete `TextPosition` returned by
`visual().hit(row, x)` rather than its index alone when preserving that
choice. The caller still sets vertical spacing and viewport policy.

This is ordered font coverage fallback and left-to-right wrap, not
OpenType shaping, kerning, Unicode bidi, colour emoji or IME. It does not
change standard text fields or desktop font selection.
