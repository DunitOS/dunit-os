# Native immutable attachment transport at viewport scale

This developer fixture checks the existing private local packet and sealed
buffer ABI, not a WebKit renderer or a displayed frame. A 960×400 ARGB-sized
buffer has 1,536,000 bytes, much larger than one 65,536-byte sealed copy. The
fixture splits each of two generations into ordered bounded chunks using
Syscalls 121–123, with a fixed test-local header. It first fills the existing
eight-packet queue before spawning the receiver; the ninth attachment must
return EAGAIN. After explicit child-only fd duplication, the sender uses
ordinary poll readiness, not a busy loop, and closes each source descriptor.
The receiver validates geometry, size, order, generation and CLOEXEC, maps
read-only, copies, closes and unmaps each attachment. It acknowledges a
generation only after verifying all bytes. Original sender bytes are mutated
after sealing to check snapshot immutability. Child exit and VFS cleanup are
checked separately.

```sh
python3 tools/test_large_frame_transport.py --accel tcg
# Use --prepare-only to build/validate the native ELF without QEMU.
```

This invokes the stock developer Minimal QEMU harness. An explicitly
selected sysroot must match the current pinned native producer fingerprint
and generated ABI headers. No syscall, queue limit, native packet format,
permissions or kernel parameter is changed.

## Observed qualification (2026-12-31)

DunitOS `18ceff5abf41c8411bb31ab52229bb81c96be9d9`, musl
`ecf96b8b191b2ce741bdaa476242c57d4c31b1b2` (kernel unchanged from 11dba33a).
Target ELF 50,520 bytes, four load segments, 241 symbols, SHA256
`2175cff519c253b682fc9bba83387e6be58ebea65e6651356a6b414ca7a7c7a7`.
The tracked-source preparation reproduced the exact earlier QEMU input bytes.
In the developer Minimal SDK-terminal image alongside independent TLS
fixtures, actual guest output verified:

- `FRAME_IPC_BACKPRESSURE_PASS eight queued attachments, ninth EAGAIN`
- `FRAME_IPC_CHILD_PASS two complete 960x400 immutable generations`
- `FRAME_IPC_PASS two 1536000-byte generations, verified contents, bounded queue`
- Guest exit 0, VFS handles clean; stock harness exit 0, markers satisfied,
  no forbidden hits.
- QEMU 10.0.13 TCG, ISO SHA256 `938d4cb2142b5ba225743501de9055f1db9bfe7cd95148267ca3c2715c0a7470`;
  full serial SHA256 `63e36f492888cd27ecf0ee040cf09c99e2125646b6dae01d21457c58e394b279`.

The fixture establishes bounded full-viewport-sized byte transport with
existing private endpoints. It does not qualify WPE's real writable
swapchain producer/consumer, rendering, frame-drop or resize recovery,
frame rates, or WebKit/UI process lifecycles. A real Web→UI implementation
must integrate with actual completed frame production, validate and discard
stale/incomplete generations, preserve process ownership and release every
buffer, and acknowledge actual native SDK presentation, not just receipt.
