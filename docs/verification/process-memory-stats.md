# Native self-process memory snapshot v1

Scope: production x86-64 kernel only. This additive read-only, self-only ABI
uses the existing synchronized resident user leaf walk. No authority, process
identity, file/image/resource limits, or global SystemStats schema changes.
AArch64 application service remains unqualified.

## Reproduction

Build the regular native terminal image with the new ABI and the development
C test included in `MUSL_CTESTS`. Use the usual SDK/musl toolchain and
`tools/gen_abi.py --check` first. The ordinary fixture can be run with:

```sh
python3 tools/qemu_test.py --build --config limine.conf \
  --markers-file tools/process_memory_stats_markers.json
```

A trusted-entropy run uses the identical image and markers, with
`"trusted_entropy": true` in the marker manifest's `run` object. The first
recorded result used a small stock terminal archive with this exact static
native test overlaid as `/app/process_memory_stats`. The ordinary release
kernel was built using the repository Rust toolchain, LLD and the existing
native target without `boot-smoke-tests`. The initial *private smoke-profile*
trial with the reduced archive reported unrelated missing-fixture smoke
failures; its result is not used as release evidence. No smoke checks were
removed or relaxed. The release trial forbids all `[FAIL]` markers.

## 29 December 2026 recorded evidence

- Kernel release ELF SHA256 `727a66de290257591fc9731113889fb308255731cc53627df7d97ab53ab779cd`.
- Native musl C test ELF SHA256 `5ae8269696bf07f58a9df2edf398319d03e08c86d94cc0ba15e7b24979286f2e`, four LOAD segments.
- Same terminal ISO both lanes SHA256 `823c3007509e632b5e010791e2147204cd4a65565bacef3c15dfa62b8e25fd95`.
- Default (no trusted entropy) QEMU: harness `ok=true`, exit 0, all markers
  present, no forbidden hits; serial SHA256 `14b15503abd79f33e7b2a4019a8459b995b80a68ef671f4d45518a65b3a6efe1`.
- Trusted VirtIO entropy QEMU: harness `ok=true`, exit 0, all markers present,
  no forbidden hits; serial SHA256 `3e9f41729f554ade5b5fd78604c00e2d797ba85ac6def31e70ea27694bb5cbba`.
- Both lanes: touch three actual own private pages and observe exactly
  +12,288 owned bytes; make one resident page inaccessible and observe
  +4,096 inaccessible bytes without adding owned bytes again; unmap and
  return to baseline. A nonleader native pthread obtains the current
  owner snapshot. The exact unsupported version and shortened size are
  refused with EINVAL without changing the sentinel output. Worker joined,
  process exited 0 and VFS handles were clean.
- ABI generator, CPU-local layout checks and actual Rust `libdunit` native x86-64
  target `cargo check` passed. This is neither a global
  memory census nor a full WebKit runtime or general physical-device claim.
