# Native x86 entropy readiness

Green Tea exposes the existing `GetRandom` syscall (ABI 101), `/dev/random`,
`/dev/urandom`, and musl `getrandom`/`getentropy`. Crypto readiness is
fail-closed and independent of existing boot/launch compatibility. No new
syscall, flag, device node or user entropy authority is introduced.

## Trusted source admission

A complete 64-byte trusted-source delivery is required before nonempty crypto
output and before renewing the 64 KiB output budget. CPU source means actual
successful RDSEED/RDRAND instruction deliveries on the current CPU, not CPUID
bits alone. All eight words must be obtained within bounded attempts. The
claimed VirtIO PCI RNG owner must deliver a complete 64-byte validated request;
short chunks can complete a request, but partial or failed requests are wiped
and never credited. Existing DMA ownership and retirement are unchanged. The
configured hypervisor entropy provider and architectural CPU RNG contracts
are platform trust assumptions, not certified by these functional tests.

Timing, clock, IRQ jitter and random-device user writes are supplemental only.
They never establish readiness or renew the output budget. The existing
ChaCha20/SHA-256 core and post-output key replacement remain in use. The RNG
lock is not held across a synchronous VirtIO request. The boot marker reports
actual readiness/source at that instant, separately from CPUID bits.

## Existing ABI behavior

- GetRandom zero length with supported flags returns zero. Existing invalid
  flag/pointer handling and 4096-byte syscall bound remain unchanged.
- If no complete trusted seed/output budget is usable, a bounded refresh is
  attempted and `EAGAIN` returned on failure for both existing flag modes,
  without copying fabricated or partial output. No indefinite wait or weak
  random fallback is exposed.
- Both random devices use the strict source; reads can short-read at the 64 KiB
  bound and report device I/O unavailability (`EIO`) when unseeded. The current
  musl blocking read adapter retries `EAGAIN` using generic VFS polling, which
  has no entropy readiness wait/notification; returning that error here would
  cause a busy-loop. Until an actual entropy wait/readiness owner exists,
  explicit EIO is the bounded fail-closed device behavior for both blocking
  and nonblocking opens. `GetRandom` retains EAGAIN. Writes supplement the
  stream but do not change readiness. Generic VFS descriptor polling is not
  entropy assurance; actual read results are authoritative.
- Previously seeded streams can finish requests inside the remaining budget.
  Requests that cannot fit require a complete new seed; if unavailable they
  return EAGAIN without touching output. A later successful complete delivery
  can re-enable output. Device loss is not disguised by timing-only reseeding.

The unmodified Mbed TLS backend uses musl SYS_getrandom. EAGAIN fails entropy
acquisition rather than substituting a source or disabling certificate checks.
Functional tests do not establish entropy strength, hardware qualification or
a production security audit. No ARM production entropy service is claimed.

## Existing ELF launch boundary

The x86 ELF ABI has historically supplied AT_RANDOM even without trusted
entropy. The approved crypto-interface change preserves ordinary-launch
compatibility but **does not claim secure stack canary/bootstrap entropy** on
such machines. The stack builder classifies AT_RANDOM as trusted only after a
successful crypto request; otherwise compatibility-only bytes come from a
separate bootstrap generator that cannot seed the crypto owner. A one-time
serial diagnostic marks this fallback.

A future separately approved launch policy should reject ordinary libc/task
admission until a trusted seed is available (or establish an explicitly scoped
no-libc recovery contract), rather than fabricating a trusted stack secret or
silently dropping AT_RANDOM. This changes whether a user session starts on
entropy-poor hardware and is not included here. The kernel terminal and early
ARM no-libc fixtures retain their existing boot contracts.

## Positive integration fixtures

Ordinary no-provider boot remains part of the native readiness evidence.
Positive test contracts that depend on crypto entropy explicitly attach one
host-backed VirtIO RNG through the QEMU harness (or provide their own separate
fixture); a ready-source marker is required. This is a test dependency, not a
production trust grant. Explicit absence and rate-limited configurations are
not modified. Native HTTPS/browser test modes similarly use one provider.
The M6 contract composers carry this requirement through combined tests.

Review separately: older netd protocol initialization still has a noncrypto
PID/uptime fallback if the native RNG is unavailable. Do not equate transport
startup with secure cryptographic readiness. Changing network availability or
ordinary application launch policy requires a separate compatibility review.
