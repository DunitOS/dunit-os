# Strict native x86 entropy readiness — 2026-12-26

Actual QEMU BIOS q35, TCG, four vCPUs, 512 MiB with the strict-candidate
kernel (`95501c5028b36172f815c5e9fb5c0316cb8eb1b5816bac84c4f56da686580a3e`),
stock native Minimal archive and private native musl/Mbed TLS 4.1.2 witness.
ISO SHA-256 `11301b6fb6010050bafdfd02ce070e3ca9d05933d1fec2aaca9c2a838cbc9be9`.
The [witness source](../../tools/fixtures/native_entropy_readiness/README.md)
uses actual syscall-facing musl and the existing Dunit-PB TLS static library,
not a mocked guest API. See [policy](../architecture/entropy-readiness.md).

| Actual guest source configuration | Actual readiness | Result |
| --- | --- | --- |
| qemu64, no RNG device | rdseed=0 rdrand=0, not-ready / none | EAGAIN/EIO, PSA unavailable, ordinary launch |
| max, no RNG device | rdseed=1 rdrand=1, ready / cpu | Native crypto/readiness success |
| qemu64, host-backed transitional VirtIO | 64B complete, ready / virtio | Native crypto/readiness success |
| qemu64, host-backed modern-only VirtIO PCI_CFG | 64B complete, ready / virtio | Native crypto/readiness success |
| qemu64, existing one-byte-per-long-period legacy VirtIO configuration | incomplete 1B; timeout, DMA retired, not-ready / none | EAGAIN/EIO, PSA unavailable, ordinary launch |

Each trusted lane returned 81,920 bytes across native GetRandom requests after
initial small requests, beyond the initial reseed budget; both random devices
used normal blocking and nonblocking opens/read/write/close. Actual upstream
Mbed TLS selftest reported 27 completed suites and all PASS, PSA init/RNG
succeeded, and the previous exact native certificate witness checked real RTC,
local X.509 signature/hostname/dates (`flags=0`), and required-verification TLS
context setup. Each app returned code 0 and the VFS handles were clean. This
is not an HTTPS network transport test.

Each unavailable lane made both supported GetRandom flag calls and getentropy
return EAGAIN with untouched output. Blocking and nonblocking reads of both
random devices returned EIO without writes to the user output; ordinary device
writes did not establish readiness. Native PSA returned -148
(`PSA_ERROR_INSUFFICIENT_ENTROPY`), and the witness returned code 0 only after
observing the expected failure. The exact stock dufetch ordinary app also
launched and returned code 0 on all five lanes. The no-source launch log
explicitly identifies AT_RANDOM as compatibility-only, not trusted entropy.
No panic, user fault, leaked VFS handle, or missing required marker.

An initial candidate returned EAGAIN for unavailable random-device reads;
actual native musl blocking `read` retried through generic optimistic VFS
polling and timed out. The final explicit EIO device error is why both
blocking and nonblocking normal native tests complete. General entropy-aware
wait/poll + wakeup and all-ordinary-process launch gating remain separate
policy work. GetRandom/getentropy retain EAGAIN.

Host qualification: actual entropy lifecycle test 1/1, existing VirtIO RNG
transport owner 13/13, and shared stack serializer 6/6 (including the
compatibility-only input and 64 historical x86 layouts). These results are
normal functionality and fail-closed readiness behavior, not entropy-strength,
physical-hardware, ARM production, or security-audit claims.

The same strict x86 kernel (SHA-256
`95501c5028b36172f815c5e9fb5c0316cb8eb1b5816bac84c4f56da686580a3e`)
and the unchanged native Dunit-PB cURL 8.24.0 executable
(`a1c2d8ae1522e62153f0d8deec083ed41f32305c96a92d0c3080318af0b800f1`)
also passed two independent local QEMU TLS 1.3 lanes with an actual ready
emulated CPU source: exact response/status 200 and Exit0 for a matching local
CA; an unrelated CA rejected by upstream Mbed TLS with Exit60 and no HTTP
request. No network authority, global trust store or physical RNG claim.
