# Opt-in Dunit text shaping kit

This is a separate SDK supplement. It does not change the default SDK graph,
bundle contents, seal, C/UI ABI, font discovery or default editor. Its line
interface accepts a bounded Latin/Arabic line with a single supplied TrueType
face, OpenType shaping, Unicode bidirectional runs and shaped-cluster carets.
An independent opt-in wrapped-paragraph interface adds the limited wrapping
and fallback described below. Neither interface supports Indic/emoji, an
IME, word segmentation, color rendering, or full bidi text editing.

From a Dunit OS checkout, prepare a **separate** Cargo cache and package
without a network connection during creation, install or use:

```sh
cargo fetch --locked --manifest-path sdk-kits/text-shaping/Cargo.toml \
  --config "net.offline=false"  # Set CARGO_HOME to your kit-only cache first.
python3 tools/sdk/text_shaping_kit.py create "$KIT_TARBALL" --cargo-home "$CARGO_HOME"
python3 tools/sdk/text_shaping_kit.py install "$KIT_TARBALL" "$KIT" --sha256 "$EXPECTED_SHA256"
python3 "$KIT/tools/text_shaping_kit.py" verify "$KIT"
(cd "$KIT" && DUNIT_SHAPING_TEST_FONT="$DUNIT_DEJAVU_SANS" cargo test --locked --offline)
```

The first command is the explicit registry fetch; subsequent steps are
offline. Use the expected SHA-256 from the kit producer, not an unexplained
digest attached to a download. The kit checks its independent file seal,
pinned Cargo lock, each vendored archive receipt, and actual license files.
It includes the original registry sources and notices under `vendor/` and
the inventory in `sources.json`. It includes neither Rust nor font assets.
The pinned Arabic tests use Dunit's stock `assets/fonts/DejaVuSans.ttf`:
`6038a160b491e121c1f12c7bccb4a9c8730296e3adc1086a059404ed84b7451c`.

Use `dunit_text_shaping::shape_line` with that same font's bytes and an
explicit or automatic paragraph direction. The result gives visual
order, font units per em, positioned glyph IDs, and logical UTF-8 byte ranges.
Convert x/y from design units to the drawing scale; y increases upward.
Paint the glyphs with the **same font**. A shaped ligature is one cluster
boundary range: e.g. `لَا` must not expose an invented internal caret.
`Caret` keeps both byte and affinity because a bidi boundary may occupy two
different x coordinates. `hit` picks the closest edge within the visually
containing cluster. It does not expose a full editor navigation policy.

The kit allows at most 4 MiB of font bytes, 4096 UTF-8 text bytes, 512 bytes
per shaped run, 128 runs and 4096 retained glyphs. It rejects unsupported
scripts, format controls, bidi isolates, hard line breaks, missing glyphs,
and invalid positions. These are input and output bounds, not a guarantee
about wall-clock shaping cost; begin with the audited stock font.

To combine the supplement with an installed base SDK, use a separate
project-local Cargo source directory containing both kits' verified vendor
entries and run Cargo offline. A dependency's own `.cargo/config.toml` is
not inherited by a separate project. Do not copy kit crates into the default
SDK/vendor or change its registry configuration. See
`docs/verification/p4-text-shaping.md` in the OS checkout for the native smoke.


## Optional wrapped paragraphs

Use `wrap_paragraph` for one Latin/Arabic paragraph up to 512 UTF-8 bytes.
The layout resolves bidi for the complete paragraph, applies per-row
L1/L2 visual ordering and actually reshapes each candidate row. It wraps
only at a whole shaped-cluster edge after U+0020, keeping the separator on
the preceding row, and stops greedily at the first non-fitting candidate.
An overwide unbreakable segment returns an error instead of clipping,
splitting Arabic letters or inventing carets. This is not UAX #14 line
breaking, hard paragraphs, justification, or a full editor policy. The
wrapper caps rows at 32, candidate boundaries at 64 and total retained
glyphs at 4096.

Rows expose their original paragraph byte ranges. At a wrap edge, a trailing
caret stays with the preceding row and a leading caret with the following
row. Use `selection` to obtain visual x intervals (possibly disjoint in a
bidi row), with both endpoints already valid cluster carets. Render row
glyph IDs with that same face; the result does not paint or automatically
pick your pixels-per-em scale.

Optionally pass up to two caller-supplied faces to `wrap_with_fallback`.
Only a missing glyph retries; the helper chooses one face for the complete
paragraph, never mixing fonts inside Arabic words. Specify the width in
each face's design units for the same display area. The host witness with
stock DejaVu Sans Mono then DejaVu Sans observes U+066E missing in Mono and
covered by Sans (SHA-256 of Mono:
`b5babc084554ebdd142fe099d8b7c573ff161738bca913723d3e84f5c3df1c78`).
This does not change font discovery, default fallback, rendering or widgets.

See `docs/verification/p4-wrapped-text-shaping.md` in the OS checkout for the
separate wrapped native witness and its staging instructions. The published
single-line witness is separate.
