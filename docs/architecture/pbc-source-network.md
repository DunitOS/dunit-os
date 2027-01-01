# Verified source download and native build

The optional source-fetch policy is distinct from the explicit reviewed
binary bundle. The first fixed source recipe uses the pinned bzip2 1.0.8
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

## Second isolated source recipe: zlib

The dedicated sealed zlib 1.4 profile admits only the exact fixed local
test endpoint, 1,569,180-byte compressed digest and separate source review.
It uses the same scope-2 one-shot HTTPS worker and untrusted on-request
notification, not new network or managed write authority. The ordinary PBC
checks the compact 560-entry SDK and native tools before requesting the
worker. It independently verifies compressed and expanded pins, the exact
311-record GitHub tar layout (one fixed commit-comment PAX record, directory
and regular records only) and all 29 selected source files before any
extraction. No archive-chosen path or PAX metadata is used. The existing
bzip2 parser is not relaxed. Native compilation and unmodified upstream
example run precede exact verification and copy/readback of five library
artifacts, with no executable or protected activation.

The [separate fixture](../../tools/fixtures/pbc_source_zlib/README.md)
qualifies real isolated TLS transfer in the Minimal supervisor and compact
DWM Live, response corruption, absent link, duplicate request and SDK
mutation before fetch. Disposable virtual NVMe whole-image hashes and
QMP counters match a no-PBC UEFI control. No public trust or direct
GitHub download inside Dunit is claimed.
