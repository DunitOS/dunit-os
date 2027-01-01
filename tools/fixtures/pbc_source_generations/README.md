# Installed source-first package generation witness

This is a separate, closed QEMU test profile, not a change to the production
installer, disk format, trusted roots or package resolution policy. It combines
the exact [installed bzip2 source profile](../../test_pbc_installed_source.py)
and the [native zlib source review](../pbc_source_zlib/README.md).

The bzip2 source is fetched through the isolated HTTPS peer and built from
source by native Clang/LLD/ar in the installed guest. The first generation is
created by the actual operator command. The second graph uses the identical
reviewed bzip2 bytes and the five independently native-built zlib 1.4 outputs
(the 160606-byte libz.a archive, *not* the host or historical GCC archive).
Only the ordinary inbox is seeded with this reviewed second graph on a fresh,
never-booted disposable disk. Both protected stages and all commit records
are created by the native broker, not seeded by the host. There is no
claim that zlib is rebuilt inside the installed guest in this test.

The test uses existing System V3/Data V3, UEFI and virtual NVMe with the
existing expanded test-only compact C geometry. It checks selection of
both graphs, native bzip2 execution, refusal to run a declared library as
an executable, stale head rejection, ambient protected writes refused,
clean fsck, offline rollback and cold reopen. Independent host parsing of
the mirrored Data metadata verifies the exact thirteen artifact hashes,
two review manifests and three journal records. ESP, System and GPT fences
must remain identical; another cold boot must retain the exact Data hash.

## Reproduce

```sh
python3 tools/test_pbc_native_source_generations.py \
  --stock /path/to/stock-minimal-initrd.img \
  --capsule /path/to/exact-bzip2-source-capsule \
  --review /path/to/original-bzip2-review.json \
  --restore /path/to/exact-native-compiler-inputs \
  --builder /path/to/original-native-bzip2-build-guest \
  --compact-builder /path/to/installed-compact-builder \
  --archive /path/to/pinned-bzip2-1.0.8.tar.gz \
  --bzip /path/to/exact-reviewed-bzip2-package \
  --bzip-review /path/to/compact-bzip2-review.json \
  --zlib /path/to/exact-native-built-zlib-package \
  --zlib-review tools/fixtures/pbc_source_zlib/review.json \
  --workdir /path/to/fresh-private-output
```

All inputs are verified against the pinned manifests. Each package root
must contain only its declared artifacts. The zlib package root must match
the five native build outputs (see the linked source proof, which includes
an actual upstream example compression/decompression test). The private
fixture creates its own test-only HTTPS peer; no private key, test root,
QEMU disk or ISO belongs in a release or commit.

This verifies a protected package graph transition and rollback, not automatic
dependency resolution, arbitrary remote catalogs, physical storage,
full rolling OS updates or a production installation recommendation.
