# Native read-only DSO above the MemFS write ceiling

The 16 MiB MemFS userspace write/truncate bound is not a universal read or
native dynamic-loader bound. This developer Minimal fixture stages a genuine
Dunit x86-64 dynamic PIE, matching native musl interpreter/libc, and a
20 MiB read-only shared-library segment through the ordinary initrd overlay.
It calls `dlopen`, resolves the DSO's real `large_dso_at` function, reads
position-dependent initialized bytes on both sides of 16 MiB and at the end
of the segment, checks zero-fill and the out-of-range sentinel, then closes
the handle. No kernel limit, loader, syscall or filesystem contract changes.

Run the stock QEMU harness via the fixture entrypoint:

```sh
python3 tools/test_large_dso.py --accel tcg
# Use --qemu-firmware /path/to/firmware only for a nonstandard host setup.
```

`--prepare-only` builds and checks the target ELF inputs without running QEMU.
An explicit `--sysroot` must be a current-pinned native producer sysroot with
matching source/compiler fingerprint and generated ABI headers. The normal
route prepares the stock sysroot. The fixture never launches QEMU manually.

## Observed qualification (2026-12-31)

OS `2ff3d5028911496d131727843ffe0f39a142b391` (kernel source unchanged from
`11dba33a`); musl `ecf96b8b191b2ce741bdaa476242c57d4c31b1b2`.
GCC 14.2.0, x86-64 baseline, QEMU 10.0.13 TCG. The tracked fixture source
produced the exact artifacts below twice via preparation. The same bytes
were extracted from the actual developer SDK-terminal Minimal ISO with the
other independent native fixtures and tested using the stock harness:

- PIE 14,592 bytes, SHA256 `f1982c2f8435b38ab2fe938002113a85c93eb6a2adaef39f3bae2114787e241d`.
- DSO 20,985,184 bytes, SHA256 `4a3d2ce267b635b70b41f876e03152968a4d7a348ab7b0a0917e3a7abbb45c28`.
- Both ELF checks passed; exact native `/system/lib/ld-musl-x86_64.so.1`
  and `libc.so` SHA256 `bfdebe880cbda8b236e682292ee58cb67a23a4846770dea78d2459f13ddfc216`.
- ISO SHA256 `98a58199d5319cc17f0478b40717ae425a0b57398b92774cc5703aa088b89b57`;
  full serial SHA256 `32c7d35cc1bf9ead5b87bed86e29026419761584195074e99d27386dc2ed6dea`.
- Actual `LARGE_DSO_PASS real mapped 20MiB readonly payload and dlclose`,
  guest exit 0, VFS handles clean; harness exit 0, no forbidden marker.

This is a bounded native boot-archive/loader read control. It does not
qualify userspace writes above the MemFS cap, detached executable replacement,
large installed-system disk files, arbitrary DSO sizes or memory use,
complete ICU data, full WebKit runtime or rendering a web page. Use it as a
control when measuring actual engine artifacts, not as a reason to raise
system limits or substitute synthetic content for a browser.
