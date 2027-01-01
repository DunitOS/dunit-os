# Scoped HTTPS package transfer and volatile Live qualification

`pbc_fetcher` is a one-shot service; only the trusted boot supervisor issues
its existing TCP-connect grant (scope 2). The worker has no raw, device,
listener, root network, or managed package-store authority. Its exact policy
and X.509 roots live under the sealed boot-services directory. It enforces
HTTPS/443, explicit identity encoding, no redirects, bounded headers/body,
a single monotonic deadline including TLS reads/writes, exact status/URL,
size and SHA-256. Only after verification does it exclusively create
`/tmp/pbc-net-inbox/bzip2.bundle`, sync and re-read. The installed supervisor
also bounds child lifetime. No direct package activation.

The first transport capsule contains one independently reviewed x86-64
bzip2 native binary, header, archive and license. PBC separately pins the
review JSON, checks every length/digest in canonical tree order and rejects
trailing bytes or arbitrary paths. `pbc -i bzip2 --network` is an explicit
prebuilt operation in the dedicated volatile test profile; default source
mode is not silently replaced. `pbc run bzip2` is intentionally limited to
help/test and stream-only compression/decompression with fresh bounded `/tmp`
files, cleared BZIP environment, child deadline and read-back. There is no
claim of a general application sandbox or installed rolling release.

New private boot option `dunit.root=live-volatile` retains archive-based
userspace GUI and existing display/input ownership, but does not discover a
GPT boot candidate or mount disk storage. Its archive supervisor receives
only existing scoped network control, never the default installer
system-control privilege; raw disk operations and fsck are disabled.
Conflicting installed-root options fail closed to recovery. Ordinary default
DWM and installed/recovery modes retain their prior behavior.

## Developer-only actual tests

`tools/pbc_network_fixture.py` generates one local OpenSSL test CA and server
certificate, plus the exact 275186-byte capsule from independently reviewed
artifacts. `tools/test_pbc_network.py` creates disposable UEFI images, checks
actual DHCP/DNS/TCP/TLS 1.3 and wire ACKs, actual bzip2 install and roundtrip,
wrong digest and prohibited redirect refusal with empty inbox, plus a real
protected installed system readback and clean fsck. A witness is explicitly
unprivileged and checks system-control denial. `tools/test_pbc_volatile.py`
adds the exact reviewed compact desktop fixture, actual desktop-ready marker,
a fresh copy of the pre-existing protected NVMe disk, full disk SHA before and
after, and matching QMP counters after the observed boot marker.

These are **isolated test images**, never release artifacts or production
trust roots. The host peer serves a fixed local `.test` origin, not public
GitHub. The stock release packaging is unchanged. Physical Wi-Fi, public
CA/redirect qualification, source build orchestration and system-generation
updates remain separate unqualified work.
