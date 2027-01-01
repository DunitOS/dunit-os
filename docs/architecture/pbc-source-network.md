# Verified source download and native build

The optional source-fetch policy is distinct from the explicit reviewed
binary bundle. The only approved source is the recipe-pinned bzip2 1.0.8
archive (810029 bytes, SHA-256
`ab5a03176ee106d3f0fa90e381da478ddae405918153cca248e682cd0c4a2269`).
The scoped fetcher downloads this exact source independently of the compiler
and writes a fresh volatile inbox after TLS, size and digest checks. No
source archive, source tree, built executable or libbz2 is included in the
network test ISO.

PBC re-verifies the archive independently before bounded gzip decompression.
It checks the exact 56 GNU tar regular records, checksum, padding, extents,
unique flat safe leaf names, fixed upstream directory and terminal zeros.
Only the eleven independently reviewed source members are extracted after
all digest checks. The adapted witness and complete reviewed SDK and native
Clang/LLD/ar then follow the fixed source-first build operation. The freshly
compiled CLI/library and four artifact hashes are independently verified
before the volatile package store is created.

`tools/test_pbc_source_network.py` qualifies actual isolated TLS source
transfer, native compilation and stream roundtrip, optional compact DWM
and disposable NVMe unchanged, plus a post-fetch tamper test that changes
one byte in the ordinary inbox and must be refused before extraction/build.
The optional `--lanes public` developer fixture sends the guest TLS stream
through the already configured HTTPS CONNECT proxy to the single fixed
`sourceware.org:443` endpoint. The fixture obtains its trust authority from
pre-existing host trust and does not embed an upstream package; the guest
re-verifies the actual external response's exact source digest and builds
it. A proxy interception CA is local developer trust, never a production
release root. This is not a direct public-CA or physical Wi-Fi test.

All test images are explicit isolated/volatile developer fixtures. Stock
DWM release packaging, public production trust, generic recipe orchestration,
installed generation selection and OS updates remain separate.
