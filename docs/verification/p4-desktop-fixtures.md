# P4 desktop fixtures: font fallback, C++ picker and UTF-8 transfers

These probes exercise narrow SDK behaviors, not full text shaping, general
browser/desktop compatibility or all clipboard and file-grant formats.
They use the existing `tools/qemu_test.py` runner, the Full developer image with
`limine_test_terminal.conf`, and stock dark theme and fonts. The archived runs
used TCG, not KVM or physical hardware.

Use a disposable checkout containing published commit
`e48079aad159a5f7084d3495f88596bb8ecd3e7a` or later, with these fixture sources.
The clipboard probe also requires the superseded-read completion fix.
See [developer image prerequisites](../build-images.md) and the [standalone C++
SDK](../sdk/standalone.md). The commands assume the source directory is the
current directory and that nightly Rust with `rust-src`, the normal developer
image toolchain, and LLVM Clang/LLD 23.1.5 are installed. Set `DUNIT_SYSROOT` to the
prepared Dunit musl sysroot and `DUNIT_LLVM_BIN` to the pinned LLVM `bin` directory
before running the C++ case. Use the same `nightly`/`rust-src` revision as the
image's build; the recorded fixtures used nightly `bd0fb336e`.

```sh
set -eu
repo=$(pwd -P)
fixtures="$repo/tools/fixtures/p4-desktop"
work=$(mktemp -d "${TMPDIR:-/tmp}/dunit-p4-desktop.XXXXXX")

stage_rust_probe() {
  python3 - "$repo" "$1" "$2" "$3" <<'PY'
import json
import os
import shutil
import sys
from pathlib import Path
repo, project, source = map(Path, sys.argv[1:4])
name = sys.argv[4]
(project / "src").mkdir(parents=True)
shutil.copyfile(source, project / "src/main.rs")
sdk = repo / "runtime/dunit"
path = json.dumps(os.path.relpath(sdk, project))
(project / "Cargo.toml").write_text(f'''[package]
name = "{name}"
version = "0.1.0"
edition = "2021"

[dependencies]
dunit = {{ path = {path}, features = ["gui"] }}
''')
(project / "Cargo.lock").write_text((sdk / "Cargo.lock").read_text() + f'''
[[package]]
name = "{name}"
version = "0.1.0"
dependencies = ["dunit"]
''')
PY
}
```

## Native font catalog

The fixture reads the shipped DejaVu Sans Mono and Sans through the actual SDK,
checks a missing font and the catalog limit, and compares fallback pixels and
combining-cluster caret boundaries with an independent, single-face canvas
render. The overlay contains the application only, not the fonts.

```sh
stage_rust_probe "$work/font-project" "$fixtures/font/catalog.rs" p4_font_catalog_smoke
CARGO_TARGET_DIR="$work/font-target" cargo +nightly build --locked --release \
  --manifest-path "$work/font-project/Cargo.toml" \
  --target "$repo/userspace/x86_64-unknown-none.json" \
  -Z build-std=core,alloc,compiler_builtins \
  -Z build-std-features=compiler-builtins-mem -Z json-target-spec
mkdir -p "$work/font-overlay/app"
install -m 755 "$work/font-target/x86_64-unknown-none/release/p4_font_catalog_smoke" \
  "$work/font-overlay/app/p4_font_catalog_smoke"
python3 tools/check_userspace_elf.py "$work/font-overlay/app/p4_font_catalog_smoke"
python3 tools/qemu_test.py --build --image-profile full --accel tcg \
  --qmp-transport stdio --timeout 360 --boot-timeout 180 --cmd-timeout 180 \
  --initrd-overlay "$work/font-overlay" \
  --markers-file "$fixtures/font/markers.json"
```

The archived ELF SHA-256 was
`19fbe6eac75c57da9f37f3323b319d5dcbd43505ddbc4bcf87fa38ac1b7e90d8`.
The archived full image contained byte-identical tracked fonts, the command
exited zero with no leaked VFS handles, and the fixture printed its pixel/caret
marker. This source is byte-identical to the tested Rust source. The build
recipe creates an equivalent dependency manifest/lock at a caller-selected
location; it does not promise identical Rust ELF bytes after relocation or a
change to source, package paths, image inputs, or toolchain.

### Wrapped fallback canvas

The separate native sample checks exact LF and soft-break rows, two caret
positions at a soft boundary, whole combining-grapheme selection, and off-screen
pixel equality against individually chosen Mono/Sans faces. Use the same
DejaVu assets from the stock development image; do not stage replacement fonts.

```sh
stage_rust_probe "$work/wrap-project" "$fixtures/font/wrapped.rs" p4_font_wrap_smoke
CARGO_TARGET_DIR="$work/wrap-target" cargo +nightly build --locked --release \
  --manifest-path "$work/wrap-project/Cargo.toml" \
  --target "$repo/userspace/x86_64-unknown-none.json" \
  -Z build-std=core,alloc,compiler_builtins \
  -Z build-std-features=compiler-builtins-mem -Z json-target-spec
mkdir -p "$work/wrap-overlay/app"
install -m 755 "$work/wrap-target/x86_64-unknown-none/release/p4_font_wrap_smoke" \
  "$work/wrap-overlay/app/p4_font_wrap_smoke"
python3 tools/check_userspace_elf.py "$work/wrap-overlay/app/p4_font_wrap_smoke"
python3 tools/qemu_test.py --build --image-profile full --accel tcg \
  --qmp-transport stdio --initrd-overlay "$work/wrap-overlay" \
  --markers-file "$fixtures/font/wrap-markers.json"
```

This sample does not qualify complex-script shaping or bidi cursor motion.

## C++20 Save picker

Use the static C++20 bootstrap profile with the rebuilt Rust C UI archive: the
fixture itself uses no C++ standard library. The test only reads a disposable
copy of the tracked `assets/tcc/workspace.c` inside the initrd. The UI sends two
real Enter presses (Save, then Replace) and must return the exact path without
writing any bytes. The screenshots check the initial picker and the actual
confirmation prompt before their respective key input.

```sh
: "${DUNIT_SYSROOT:?set to the prepared Dunit musl sysroot}"
: "${DUNIT_LLVM_BIN:?set to the pinned LLVM bin directory}"
mkdir -p "$work/cxx-overlay/app" "$work/cxx-overlay/assets/p4-picker"
install -m 644 "$fixtures/picker/startup.toml" \
  "$work/cxx-overlay/assets/p4-picker/startup.toml"
install -m 644 assets/tcc/workspace.c "$work/cxx-overlay/assets/p4-picker/input.c"
PATH="$DUNIT_LLVM_BIN:$PATH" CARGO_TARGET_DIR="$work/cxx-rust-target" \
  python3 tools/ensure_c_ui.py --sysroot "$work/cxx-sdk"
python3 tools/dunit_sdk.py --sysroot "$DUNIT_SYSROOT" \
  --output "$work/cxx-profile" --cxx-bootstrap static
profile="$work/cxx-profile/cxx-bootstrap-static.json"
python3 tools/sdk/dunit_cxx.py --profile "$profile" --llvm-bin "$DUNIT_LLVM_BIN" \
  -c -o "$work/cxx-picker.o" "$fixtures/picker/save.cpp"
python3 tools/sdk/dunit_cxx.py --profile "$profile" --llvm-bin "$DUNIT_LLVM_BIN" \
  --link-only -o "$work/cxx-overlay/app/p4_cpppicker" \
  "$work/cxx-picker.o" "$work/cxx-sdk/lib/libdunit_ui.a"
python3 tools/check_userspace_elf.py "$work/cxx-overlay/app/p4_cpppicker"
python3 tools/qemu_test.py --build --image-profile full --accel tcg \
  --qmp-transport stdio --timeout 360 --boot-timeout 180 --cmd-timeout 180 \
  --initrd-overlay "$work/cxx-overlay" \
  --markers-file "$fixtures/picker/markers.json"
```

Generate the independent expected pixels using the direct Rust component with
those same inputs. Temporarily place the reference in the component test
folder of the disposable checkout and remove only that file after the test:

```sh
(
  reference=runtime/dunit-component/tests/p4_cpppicker_reference.rs
  test ! -e "$reference"
  cp "$fixtures/picker/reference.rs" "$reference"
  trap 'rm -- "$reference"' EXIT
  P4_CPP_PICKER_REFERENCE="$work" CARGO_TARGET_DIR="$work/cxx-host-target" \
    cargo +nightly test --locked --manifest-path runtime/dunit-component/Cargo.toml \
    --test p4_cpppicker_reference
)
python3 "$fixtures/picker/verify_pixels.py" "$work" build/p4-cpp-picker
```

The independent verifier requires the complete 640×500 RGB canvas in each PPM.
Both archived captures matched at (100,100). The C++ source, markers, desktop
configuration, reference source, and verifier here are byte-identical to the
ones used for that run. Compare build hashes only with equivalent input files
and toolchain. The run linked an ELF with SHA-256
`a76fdc7d63a6865ffcf109dd5cfaa5150375529afb9930207cf6a729a9b784d7`;
the disposable file was 8,005 bytes with SHA-256
`e03cf2b37cd126e631c0cf4554ac82c11835acd869ed3db6ea438077950c538f`.
The receipts refer to their actual historical images and applications, not a
fresh image rebuilt by these commands. No binary captures or SDK copies are
required in source control.

## Native Rust ↔ C++20 text clipboard

Two separately launched apps exchange exact UTF-8 in both directions. The Rust
endpoint submits two default SDK `Session` paste requests back-to-back before
pumping replies. The real broker must finish the older transfer with
`Cancelled` and the newer one with `Ok`; only the newer editor context may be
applied. A separate Tab/Ctrl+V sequence checks ordinary paste into a real
controlled widget. The fixture uses literal test strings in the disposable
VM, never a host or user's clipboard.

Use the static `profile` and `cxx-sdk` from the picker build above, built from
the checkout being tested. The staging function in the initial setup puts the
Rust manifest and lockfile outside the checkout.

```sh
stage_rust_probe "$work/clipboard-project" "$fixtures/clipboard/native.rs" p4_rust_clipboard
CARGO_TARGET_DIR="$work/font-target" cargo +nightly build --locked --release \
  --manifest-path "$work/clipboard-project/Cargo.toml" \
  --target "$repo/userspace/x86_64-unknown-none.json" \
  -Z build-std=core,alloc,compiler_builtins \
  -Z build-std-features=compiler-builtins-mem -Z json-target-spec
mkdir -p "$work/clipboard-overlay/app" "$work/clipboard-overlay/assets/p4-clipboard"
install -m 755 "$work/font-target/x86_64-unknown-none/release/p4_rust_clipboard" \
  "$work/clipboard-overlay/app/p4_rust_clipboard"
install -m 644 "$fixtures/clipboard/startup.toml" \
  "$work/clipboard-overlay/assets/p4-clipboard/startup.toml"
python3 tools/sdk/dunit_cxx.py --profile "$profile" --llvm-bin "$DUNIT_LLVM_BIN" \
  -c -o "$work/cxx-clipboard.o" "$fixtures/clipboard/bridge.cpp"
python3 tools/sdk/dunit_cxx.py --profile "$profile" --llvm-bin "$DUNIT_LLVM_BIN" \
  --link-only -o "$work/clipboard-overlay/app/p4_cxx_clipboard" \
  "$work/cxx-clipboard.o" "$work/cxx-sdk/lib/libdunit_ui.a"
python3 tools/check_userspace_elf.py "$work/clipboard-overlay/app/p4_rust_clipboard" \
  "$work/clipboard-overlay/app/p4_cxx_clipboard"
python3 tools/qemu_test.py --build --image-profile full --accel tcg \
  --qmp-transport stdio --timeout 360 --boot-timeout 180 --cmd-timeout 180 \
  --initrd-overlay "$work/clipboard-overlay" \
  --markers-file "$fixtures/clipboard/markers.json"
```

The archived full TCG run on an `8cd6334` image used the exact additive probe
sources, configuration and markers here. Both processes exited 0; the stock
broker trace and the fixture both confirmed Cancelled/Ok and exact text.
The embedded Rust ELF SHA-256 was
`55fa016d91466761e2046e9d113e9d3c05c718c7c6d0843351f0e17bcb0d8f08` and
C++ ELF SHA-256 was
`80d71368a9863362c62ab5cbc164913e3ed2bfb3712b02632333841c735f3f07`.
This fixture makes no claim about RGBA, custom MIME, file capability mediation,
or permission revocation in a port.

## Source replay on the published commit

The fixture build commands were rerun in a separate checkout at `e48079a`.
Both rebuilt applications are valid static four-LOAD ELF files. Their hashes
and lengths differ from the separately built, historically booted probes:

| Application | Archived bytes | Rebuilt bytes | Rebuilt ELF SHA-256 |
| --- | ---: | ---: | --- |
| Font catalog | 134,832 | 134,912 | `319accb8f0d8d050ed0367f827d74a8a2b04be26b6e8726eb0483752be45c3b7` |
| C++20 picker | 2,299,344 | 2,300,064 | `7ce0b79ef8dd1577f5f45ddce4a3366d46eca41cf0fed587c518be992ea04826` |

The rebuilt picker references are byte-identical to the historical expected
images and independently match every pixel of both archived captures. This
source rehearsal did not boot the rebuilt ELF files; use the QEMU commands
above to qualify a new build.

The clipboard sources also rebuilt at `e48079a` plus the superseded-read fix.
These four-LOAD ELF files were ELF-checked, not booted. The C++ replay uses the
current checkout's rebuilt UI archive; the historical C++ probe linked the
previous picker archive. The native C++ and Rust ELF lengths and digests were:

| Clipboard endpoint | Archived bytes | Rebuilt bytes | Rebuilt ELF SHA-256 |
| --- | ---: | ---: | --- |
| Rust | 1,760,696 | 1,760,408 | `4be09658626f791d2a5b345fc4b5bc9f4cd3195088e0db1187ca29c30978e091` |
| C++20 | 2,298,032 | 2,332,624 | `bcb052d90327583b888c5de133817213756072f132ed8dfc21a4c4cc26d6545f` |
