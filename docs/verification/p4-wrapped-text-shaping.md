# Opt-in wrapped shaping checkpoint

The standalone wrapped witness passed a native QEMU TCG checkpoint. It does
not replace the [single-line native result](p4-text-shaping.md).
`p4_text_shaping_wrap_smoke` checks exact UTF-8 wrap rows and Arabic glyph
and mark metrics, L1 trailing-space resolution and L2 reordering, preserved
caret affinities, disjoint visual selection, and a whole lam-alef cluster.
It checks whole-paragraph fallback from stock DejaVu Sans Mono to Sans when
U+066E is missing, plus limit and invalid-input rejections. It does not
qualify widget rendering, font discovery, Indic or emoji, UAX #14 line
breaking, or a full editor. The font lookup fixture is independent.

## Native checkpoint, 2026-12-22

The fixture was built offline as a Rust-only static x86-64 ELF from source
base `a9619b18e9c1765200305619f96ca8da7ca617da` plus this wrapped source
change, with the exact locked shaping dependencies. The checkpoint did not
build or test a packaged standalone SDK. It used `tools/qemu_test.py` in a
separate one-vCPU QEMU TCG DWM SDK Terminal boot with pre-TLS image material
from `eedb7c9198e5531dbda0444e3929d3c237a06b01`. The warm pack had the same
572 stock DWM archive entries and only the extra standalone CLI. It did
not carry the eight earlier graphics and single-line fixture overlays.
The kernel, boot configuration, stock fonts and earlier matching
libc/interpreter pair were unchanged. There was no default app registration,
font replacement or right grant for the wrapped probe.

| Verified input or output | SHA-256 |
| --- | --- |
| Developer ISO | `7135533afd7adba0401bc9d614903f5a738ad27f16d44bdc20cb27d3a8dc38aa` |
| Embedded root archive | `3c6fd83d105700752d217281c393a077319db82c55410194b41ac6912f2815d1` |
| Executed static ELF | `1ee6661cc690ae8a83c4493c4a01992eac310ea211e5c436d02dece5c822ddbf` |
| Pre-TLS libc and interpreter (each) | `f15f0df7c6142d0cd871cca1cb7d66896a3082c4bc1626830e48afac505f1f8e` |
| [Marker manifest](../../sdk-kits/text-shaping/fixtures/wrapped-markers.json) | `860cdf412782fcf3c99060be1104a9fc103859dad72513576f53ad9428e0c65c` |
| Complete guest serial log | `e532b05616038182e59ea2b0cabb8ce0baa2db1cfe129c7fcab0712c7f9c7319` |

The raw serial confirms all four ordered witnesses: the per-row bidi
ordering and Arabic glyph metrics, disjoint selections and ligature
carets, whole-face fallback, and refusal of an unsupported bidi control,
an invalid font, an overwide word or zero width, and text/break/row
bounds. The attributed foreground process exited 0 with clean VFS handles
and no panic or post-ready user fault. This does not qualify the current
OS image or its libc, installed SDK, widget rendering, font discovery,
KVM or physical hardware.

## Staging with a separately installed kit

Install and verify a separately packaged kit **containing** the wrapped
sources and fixture. Do not edit the installed kit, the base SDK, its vendor
tree, or the original fixture or marker contract. Use the same supported
Rust nightly and rust-src lock as the verified SDK, and the same reviewed
13-package kit closure. The wrapped native project can be staged explicitly:

```sh
RUST_SOURCE="$(rustc +nightly --print sysroot)/lib/rustlib/src/rust/library"
python3 tools/sdk/stage_text_shaping_smoke.py --fixture wrapped \
  --sdk "$SDK" --kit "$WRAPPED_KIT" --rust-source "$RUST_SOURCE" --project "$PROBE"
(cd "$PROBE" && cargo +nightly generate-lockfile --offline)
python3 tools/sdk/stage_text_shaping_smoke.py --check-lock --kit "$WRAPPED_KIT" --project "$PROBE"
(
  cd "$PROBE"
  CARGO_TARGET_DIR="$PROBE/target" cargo +nightly build --locked --offline --release \
    --target "$SDK/userspace/x86_64-unknown-none.json" \
    -Z build-std=core,alloc,compiler_builtins \
    -Z build-std-features=compiler-builtins-mem -Z json-target-spec
)
mkdir -p "$OVERLAY/app"
install -m 755 "$PROBE/target/x86_64-unknown-none/release/p4_text_shaping_wrap_smoke" \
  "$OVERLAY/app/p4_text_shaping_wrap_smoke"
python3 tools/check_userspace_elf.py "$OVERLAY/app/p4_text_shaping_wrap_smoke"
```

Stage only that ELF in a compatible planned developer Terminal image,
without an app registration, fonts override or access changes. Check the
actual packed ELF, marker manifest and both stock fonts against the expected
inputs. The stock DejaVu Sans SHA-256 is
`6038a160b491e121c1f12c7bccb4a9c8730296e3adc1086a059404ed84b7451c`;
DejaVu Sans Mono is
`b5babc084554ebdd142fe099d8b7c573ff161738bca913723d3e84f5c3df1c78`.
Use only a verified image; do not modify an older qualified image to insert
the new app. For the DWM composition use:

```sh
python3 tools/qemu_test.py --iso "$ISO" --image-profile dwm --accel tcg --cpus 1 \
  --qmp-transport stdio --timeout 360 --boot-timeout 180 --cmd-timeout 120 --workdir "$RUN" \
  --markers-file "$WRAPPED_KIT/fixtures/wrapped-markers.json"
python3 tools/check_wrapped_text_shaping_guest.py "$RUN/qemu-serial.full.log"
```

The second command checks the preserved serial for exactly one foreground
run, four ordered stdout witnesses, exit 0 and clean VFS, and rejects
wrappers, duplicates, misattributed output and faults. The serial check
cannot establish image or input identity. Keep the matching image, ELF,
marker, source and stock font hashes alongside the actual serial.
