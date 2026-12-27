# Ordinary legacy XFR1 text regression
Two normal installed single-window SDK apps negotiate the existing XFR1
clipboard path (no MULTI/scoped text clipboard). Actual Ctrl+C and Ctrl+V
transfer the exact benign UTF-8 sample. The source then exits normally;
the target pastes the original text again, proving the pre-existing durable
snapshot lifecycle, and exits. This deliberately does not bridge or test
new scoped clipboard data; no DnD/custom formats or broader security claims.

Build with pinned native nightly, same flags as the scoped fixture:
```sh
cargo build --release --target ../../../userspace/x86_64-unknown-none.json -Z build-std=core,alloc -Z build-std-features=compiler-builtins-mem -Z json-target-spec --locked --offline
```
Stage using `tests/stage.sh` and ordinary legacy Screen staged ISO base, then
run `python3 tests/live.py ISO OUTPUT --os DUNIT_OS_ROOT --firmware QEMU_FIRMWARE`.
The real QEMU evidence checks distinct PIDs, actual legacy input and repaint,
source/target Exit0 and reaping.
