# Ordinary legacy native title witness

This fixture uses the existing native authenticated GUI-v1 transport, exact
HELLO feature mask 0, one top-level surface and one genuine capability-backed
committed image. It then uses ordinary SetTitle requests only: initial
manifest fallback, IIII, WWWWWW, and empty (restore manifest fallback).
The host QMP driver checks exact fixed content geometry and unchanged content
pixels, actual changed titlebar pixels for each accepted metadata update,
pixel-identical original/restored manifest title, and native Exit0/reaping.
No fabricated geometry, screenshots, untrusted input or privileged service.

Build from this directory with the pinned native toolchain:

```sh
cargo build --release --target ../../../userspace/x86_64-unknown-none.json -Z build-std=core,alloc -Z build-std-features=compiler-builtins-mem -Z json-target-spec --locked --offline
```

Use the ordinary disposable native Screen witness stage as base with
`tests/stage.sh` (its inherited DUNIT_STAGE3_WM variable points at the exact
title-capable native compositor candidate). It installs the fixture as a
normal app in the local test overlay. Run
`python3 tests/live.py ISO OUTPUT --os DUNIT_OS_ROOT --firmware QEMU_FIRMWARE`.
The host test requires Pillow and NumPy, logs actual QEMU activity and emits
screenshots/title crops and a SHA-256 receipt. This does not claim independent
hardware, arbitrary Unicode text shaping, title security guarantees or ARM.
