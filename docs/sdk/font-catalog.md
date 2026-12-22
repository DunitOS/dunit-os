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
`VisualLine::x`. Only a single logical left-to-right line is supported with
the editor's input limits. This is coverage fallback, not OpenType shaping,
kerning, bidi, colour emoji, wrapping or IME; those remain separate work.
