# Opt-in Dunit text shaping kit

This is a separate SDK supplement. It does not change the default SDK graph,
bundle contents, seal, C/UI ABI, font discovery or default editor. The kit's
only text scope is a bounded Latin/Arabic line with a single supplied TrueType
face, OpenType shaping, Unicode bidirectional runs and shaped-cluster carets.
It does not wrap, fall back to another font, support Indic/emoji or provide an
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
