# Installed first zlib source generation

This is a closed, opt-in installed test profile. The existing private
operator endpoint accepts `pbc -i zlib` only with its mutually exclusive
immutable installed-zlib marker and the exact fixed zlib HTTPS policy.
It refuses bzip2 and binary fallback in this profile, before starting the
one-shot service. The ordinary PBC preflight verifies the exact compact
560-entry native C SDK, builder, source review and five-artifact package
review before the broker requests its existing scoped fetcher. The ordinary
worker receives no new network or managed write grant; after the fetch it
independently verifies compressed and raw tar hashes, extracts only the
29 reviewed source files into a fresh volatile directory and builds native
zlib 1.4 with the relocated exact native compiler driver. The unmodified
upstream example executes, and all five outputs are compared to the same
native archive review used by the earlier Live profile.

The native broker opens only the exact verified volatile candidate and
immutable manifest, passes the same existing bounded read grants to the
managed stage worker, and creates the first generation. It does not replace
an existing graph or alter the installed immutable System, ESP or GPT.
A library-only package is not presented as an executable. A cold offline
boot independently reopens the exact selected generation, with the same
Data bytes. Invalid source, absent link and tampered compiler context
refuse without creating a protected stage or journal. No boot prefetch,
arbitrary endpoint, general resolver, production CA or new installer
layout is enabled.

## Reproduce

Use the exact native compact C SDK/toolchain inputs described in
[the earlier source proof](../pbc_source_zlib/README.md). Build the
relocated driver with the pinned host tools:

```sh
# Exact DUNIT_SYSROOT, DUNIT_LLVM_BIN and DUNIT_BUILTINS as the Live source proof.
OUTPUT=/path/to/fresh-builder tools/fixtures/pbc_source_zlib/build-installed-builder.sh
python3 tools/test_pbc_installed_zlib_source.py \
  --restore /path/to/exact-compiler-inputs \
  --sdk-inventory /path/to/compact-sdk-inventory.json \
  --builder /path/to/fresh-builder/zlib-build-guest \
  --archive /path/to/pinned-zlib-99623ef.tar.gz \
  --workdir /path/to/private-output
```

The test uses the existing formatter/boot packer with a disposable regular
384 MiB virtual disk, 160 MiB compact C System V3, Data V3 and virtual NVMe.
It starts the actual managed operator shell via the normal UEFI TCG harness.
The host seeds only the immutable test context; no source archive, built
zlib package or generation control record is preloaded. Each negative
case starts from a separate fresh disk. No physical device or production
installer change is required, and no test PKI, disk, ISO, private key or
test CA belongs in the repository or release.

This qualifies a second closed source recipe on an installed guest, not
general recipe execution, physical Wi-Fi, public GitHub download, production
trust or whole-OS rolling release. The prior bzip2 and Live regression
profiles remain distinct.
