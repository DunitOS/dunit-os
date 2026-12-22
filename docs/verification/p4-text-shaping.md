# Opt-in P4 text shaping kit

The [independent kit](../../sdk-kits/text-shaping/README.md) contains exact
Latin/Arabic OpenType shaping and Unicode 16 bidi inputs. It does not change
the default SDK distribution. The native witness uses the stock DejaVu Sans
font, a real lam-alef ligature, nonzero mark offsets, exact off-screen pixels,
and two visual caret choices at the same logical byte boundary which both
round-trip through hit testing. It also checks native rejection of malformed
and oversized fonts, oversized text and runs, and unsupported scripts and
format controls.

After installing and verifying the base SDK and the independent kit under
separate directories, prepare a project in a **third** directory. Staging
makes relative links to their sealed vendor directories without modifying
either install. For this fixture use the same Rust nightly and rust-src as
the base standalone SDK. Staging verifies the installed rust-src lock against
the base SDK and adds links to its original vendor files when needed by
Cargo's separate build-std resolver. Those toolchain inputs are not kit
dependencies or additions to the default SDK.

```sh
RUST_SOURCE="$(rustc +nightly --print sysroot)/lib/rustlib/src/rust/library"
python3 tools/sdk/stage_text_shaping_smoke.py --sdk "$SDK" --kit "$KIT" \
  --rust-source "$RUST_SOURCE" --project "$PROBE"
(
  cd "$PROBE"
  cargo +nightly generate-lockfile --offline
)
python3 tools/sdk/stage_text_shaping_smoke.py --kit "$KIT" --project "$PROBE" --check-lock
(
  cd "$PROBE"
  CARGO_TARGET_DIR="$PROBE/target" cargo +nightly build --locked --offline --release \
    --target "$SDK/userspace/x86_64-unknown-none.json" \
    -Z build-std=core,alloc,compiler_builtins \
    -Z build-std-features=compiler-builtins-mem -Z json-target-spec
)
mkdir -p "$OVERLAY/app"
install -m 755 "$PROBE/target/x86_64-unknown-none/release/p4_text_shaping_kit_smoke" "$OVERLAY/app/p4_text_shaping_kit_smoke"
python3 tools/check_userspace_elf.py "$OVERLAY/app/p4_text_shaping_kit_smoke"
python3 tools/qemu_test.py --build --image-profile full --accel tcg \
  --markers-file "$KIT/fixtures/markers.json" --initrd-overlay "$OVERLAY"
```

The lock check rejects drift in the actual project's shaping dependency
closure, even if a future base SDK offers alternative registry versions.
Run it after any intentional project lock regeneration. The external
locked build must use that checked lock.

## Native checkpoint, 2026-12-22

The independently built static witness ran through `tools/qemu_test.py` in a
separate 1-vCPU QEMU TCG Terminal boot of the exact DWM developer image.
The image was packed from `eedb7c9198e5531dbda0444e3929d3c237a06b01` with
separate renderer correctness fixtures. The shaping kit was not linked into
any stock application: only `/app/p4_text_shaping_kit_smoke` was added for
an explicit Terminal `exec`, without a catalog entry, permissions, library,
or font override. The actual packed archive and the original marker
manifest were checked before the run.

| Verified input or output | SHA-256 |
| --- | --- |
| Developer ISO | `c09815ae88f82df5c24a1daf8b45a8c5a6cf0ffd4ad237c6e5241f6f75aa1e75` |
| Executed static ELF | `af21e895a331a7f32d76c0301c354c18973e71c392565757e95fb18568749144` |
| Stock DejaVu Sans | `6038a160b491e121c1f12c7bccb4a9c8730296e3adc1086a059404ed84b7451c` |
| [Marker manifest](../../sdk-kits/text-shaping/fixtures/markers.json) | `a623ecef0c77fec8a84187e51b4c2156a01bd65021cd3396c697e19533b29b76` |
| Complete guest serial log | `0318c6d907744a6f9367b49919392062b1823363e009610c7cc6a53a13994d6d` |

The guest confirmed Arabic GSUB/GPOS pixels and the lam-alef cluster, mixed
bidi digits and two caret affinities, and rejection of invalid input and
resource limits. The foreground process exited 0 with clean VFS handles and
no panic or post-ready user fault. These are fixture results, not release,
KVM, physical hardware, or display performance qualification.

The native witness is not a new text widget, font lookup or fallback,
wrapped shaping, selection behavior, persistent service, or demonstration
of Indic, emoji, or arbitrary Unicode layouts.
