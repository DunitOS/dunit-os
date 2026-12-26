# Native initial userspace stack

The shared Green Tea Rust stack planner (`kernel/src/elf/initial_stack.rs`)
receives sealed ELF metadata and bounded argv/environment, computes the complete
layout without allocation or writes, then preflights the detached user address
space before publishing any initial register state. The architecture-specific
difference is entry alignment: x86-64 System V function entry is 8 modulo 16;
AArch64 AAPCS64 SP is 0 modulo 16. The same Dunit entry arguments occupy
RDI/RSI/RDX or x0/x1/x2 respectively.

The actual x86 spawn and exec loader uses this implementation. Dunit ABI v1
argc, argv pointers and NUL, envp pointers and NUL, and auxiliary vector
contain the same PHDR, PHENT, PHNUM, ENTRY, PAGESZ, SECURE, random pointer,
and interpreter base when required. Header-less x86 static images still
copy the exact header table to the stack. The strict static AArch64 ELF
plan requires an already mapped PHDR. Embedded NUL, overlong or excessive
arguments, inconsistent headers, arithmetic overflow, and stack exhaustion
reject before any sink write.

The x86 loader supplies genuine AT_RANDOM only while the kernel has a complete
trusted-source seed and available CSPRNG budget. To retain the existing launch
ABI on machines without a qualified seed, the compatibility-only AT_RANDOM
path is explicitly untrusted and uses a separate generator; it must not be
claimed as secure process startup. This does not admit cryptographic random
requests. Requiring trusted entropy before all ordinary launches is a separate
policy decision. See [entropy readiness](entropy-readiness.md). The explicitly
selected private early AArch64 static no-libc fixture omits AT_RANDOM because no
production entropy service has been qualified there. Production libc/TLS
startup and ordinary ARM task admission are not yet enabled. The stack writer
is not a process scheduler or ABI extension.

Each mapping owner must remain private and stable through whole-range
writable-page preflight and checked sink copies. If preflight fails, no
writes occur; if a physical write fails, the caller destroys the unpublished
image rather than admitting partial state. Existing x86 suspended-spawn and
detached-exec ownership/rollback policy is retained.

## Verification

`tools/test_initial_stack.rs` tests 64 exact full-stack x86 byte layouts
against the previous x86 algorithm, ARM SP/register/argv/env/auxv alignment,
maximum-size page-spanning strings, malformed data, preflight failure
with zero writes, and failed sink returning no usable context. The same
test source, compiled as a CLI without `--test`, reads real AArch64 ELF
files through the shared static plan and validates the serialized stack.

The opt-in `arm-el0-probe` feature supports an external fourth private
ELF module, tagged `dunit-el0-stack`. It enters the actual Rust
`libdunit::init_runtime` contract and validates argument/environment access,
argv/envp terminators, the auxiliary vector, and executable PHDR coverage.
Exit(43) is accepted only from this test; the ordinary kernel does not
dispatch these fixture calls. The bootloader module is optional for the
existing three-ELF probe, and no default kernel executes it.

Build the external fixture with the actual native wrappers:

    CARGO_TARGET_DIR=build/stack-fixture-target cargo rustc --locked --release \
      --manifest-path tools/fixtures/arm64_el0_stack/Cargo.toml \
      --target aarch64-unknown-none-softfloat -Z build-std=core,alloc \
      -Z build-std-features=compiler-builtins-mem -- \
      -C link-arg=-z -C link-arg=max-page-size=0x1000 \
      -C link-arg=-z -C link-arg=noexecstack

Pass the resulting `arm64_el0_stack` ELF as `--stack` in
`tools/arm64_el0_probe_image.py`, alongside its existing probe, fault, and
timeout fixtures. Use `tools/arm64_el0_stack_markers.json` in the QEMU
harness to require real Exit(43), original EL0/fault/timeout/reentry/reclaim
checks, and allocator smoke checks. This is native-QEMU evidence, not
physical ARM hardware qualification or full ARM userspace support.
