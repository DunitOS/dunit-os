# Ordinary native scoped text clipboard
Two normal installed SDK apps launch with the same fixture executable, distinct
authenticated connections/PIDs and role from their installed application ID.
Each offers the scoped clipboard profile plus multi/screen/related/modal; the
test checks exact negotiated features 496. A real user click and Ctrl+C
publishes a 26-byte UTF-8 sample, after a benign local SDK overlength check
returns EFBIG (no oversized wire packet). A real click and Ctrl+V in the
other process must read the exact sample and repaint. Source normal close and
disconnect clear the owner-bound scoped selection; a second paste in the
surviving target must be empty. Both ordinary clients exit cleanly.

This checks the bounded 192-byte inline path only. No legacy clipboard bridge,
custom MIME, file, DnD, host clipboard, persistence or untrusted-input/security
claim. The legacy regression fixture separately exercises the old durable XFR1
snapshot after source exits; that store remains independent.

Build in this directory using pinned nightly:

```sh
cargo build --release --target ../../../userspace/x86_64-unknown-none.json -Z build-std=core,alloc -Z build-std-features=compiler-builtins-mem -Z json-target-spec --locked --offline
```

Set the paths described by `tests/stage.sh` (ordinary legacy Screen staged ISO
as base, exact clipboard-enabled native WM, normal minimal native build) and
run that script with an unused output path. Test:
`python3 tests/live.py ISO OUTPUT --os DUNIT_OS_ROOT --firmware QEMU_FIRMWARE`.
The actual QEMU receipt checks visible pixel badges, event/result markers,
distinct process IDs, and both exits.
