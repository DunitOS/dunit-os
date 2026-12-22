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

## Optional directory-capability lookup

An application may instead use `dunit::canvas::discover_fonts` with an
explicit existing read-only directory capability. This does not search the
user's home, open a default font directory, recurse, access a device or
alter the catalog above:

```rust
use dunit::{canvas::{discover_fonts, FontCatalog}, transfer::File};

let root = File::open("/assets/fonts", false)?;
let fonts = discover_fonts(&root)?;
let face = fonts.select_for_scalars("Aٮ", Some("DejaVuSansMono.ttf"))
    .map_err(|_| dunit::Error(dunit::errno::EINVAL))?;
assert_eq!(face.map(|candidate| candidate.name()), Some("DejaVuSans.ttf"));
let catalog = FontCatalog::from_faces(
    fonts.faces().iter().map(|candidate| candidate.font().clone()).collect()
).ok_or(dunit::Error(dunit::errno::ENOENT))?;
```

Discovery uses the existing capability snapshot, opens only validated
single-component child names, and never opens a constructed ambient path.
The existing directory snapshot can allocate for up to 1024 entries.
Only after that bounded snapshot returns does the lookup reject more than
64 entries, before any child opens or font-byte reads. The 64-entry limit
does not reduce the underlying snapshot allocation.
It accepts up to eight regular case-insensitive `.ttf` candidates. It rejects unsafe or duplicate
candidate names, files over 4 MiB, and total returned data over 16 MiB;
unavailable or parser-rejected files otherwise do not block valid faces.
Use a stable caller-curated directory for a repeatable result; discovery
is not an atomic snapshot of all file contents. A denied directory listing
returns its original permission error without any alternative search.
Individually denied children are skipped without granting access; if no
face can be read and parsed, discovery returns ENOENT.
Byte-identical aliases share one parsed face (the canonical name is the
first in UTF-8 order) and still honor an exact filename preference.
The portable implementation is in `dunit_text::lookup` and uses a caller
listing and bounded reader rather than any operating-system search policy.

Exact nonzero cmap glyph IDs, in range for the selected face, are required
for every queried scalar. The query checks at most 256 UTF-8 bytes.
A covering preferred filename wins, then ascending UTF-8 order (not locale,
family/style names, fontconfig or a style matcher). No face means no match.
A parsed face and its original bytes remain tied together; the result alone
does not imply a shaped sequence or a compatible renderer.

The stock DejaVu Sans maps U+1F600 to glyph 5857 with a monochrome outline;
DejaVu Sans Mono does not map it. Neither maps the complete woman/laptop
sample. Join controls, variation selectors and emoji tag sequences are
not accepted as scalar queries; these stock files have no colour glyph
tables. This is coverage evidence, not colour emoji, ZWJ shaping or a
complete fallback policy.
