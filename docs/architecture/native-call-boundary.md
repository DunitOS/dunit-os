# Native call boundary

The canonical `abi/syscalls.abi` and `abi/errno.abi` generate
`kernel/src/native_syscall_numbers.rs`, the single Rust syscall enum, numeric
decoder, and signed errno definitions used by the x86 production syscall
module and the private AArch64 vector qualification path. Normal kernels do
not decode the feature-gated SmokeDone number; existing reserved holes remain
holes. `tools/gen_abi.py --check` verifies every generated kernel and userspace
file against the same manifests. The exhaustive production dispatch match
must still compile for all defined variants. This does not change any ID,
negative errno, handle right or wire protocol.

`kernel/src/native_call.rs` captures the native call as a number and exactly six
unsigned 64-bit arguments. The legacy x86 assembly still passes the same seven
scalar arguments into the existing symbol, which normalizes once, retires
the same stale wait invocation, checks the same seat authority, and runs its
unchanged production service match. A known number is not itself authority or
a guarantee a call is functional.

The kernel-captured saved x86 restart frame continues to require RIP+2=RCX and
the original syscall number/arguments/stack. The new shared CallSite helper
preserves those inputs. The existing scheduler-issued wait invocation ID and
saved call-site match still govern actual restart eligibility; merely having a
CallSite does not authorize restart.

For AArch64, the vector's trusted lower-AArch64 EL0t SVC #0 syndrome must have
an A64 instruction length, aligned ELR/SP, and a checked instruction PC
ELR-4. The number is x8; x0..x5 are copied into an immutable call envelope
before x0 becomes the signed result. Only the private test currently uses
this boundary; it returns to the saved ELR and does not implement ARM
scheduler restart, signal delivery, process admission or syscalls. Hardware
mapping ownership/authority remains outside the envelope.

## Evidence

`tools/test_native_call.rs` compares every manifest ID and reserved hole
(including the feature gate in both host builds), all existing errno constants,
the x86 saved restart condition, AArch64 register mapping, and malformed/non-native
traps. Existing wait admission and interruption tests continue to exercise the
same production ownership code.

The native ARM fixture in `tools/fixtures/arm64_native_call` is compiled with
actual libdunit and runs through the existing optional arm-el0-probe harness.
It sends unknown x8=-1 with six distinctive original args, verifies the
negative ENOSYS result, then invokes **manifest-defined AbiQuery** and
verifies ENOSYS again. It exits with 42 only after both responses are genuine.
That intentionally demonstrates that knowing a syscall's ID does not make
the service available on the bootstrap. The terminal test completion is not
a production Exit service. Previous EL0 fault, watchdog, real initial stack,
repeat and exact PMM reclaim probes remain mandatory in the full proof.

Build this fixture as a private external native Dunit ELF:

    CARGO_TARGET_DIR=build/native-call-fixture-target cargo rustc --locked --release \
      --manifest-path tools/fixtures/arm64_native_call/Cargo.toml \
      --target aarch64-unknown-none-softfloat -Z build-std=core,alloc \
      -Z build-std-features=compiler-builtins-mem -- \
      -C link-arg=-z -C link-arg=max-page-size=0x1000 \
      -C link-arg=-z -C link-arg=noexecstack

Use it in place of the older unknown-call-only `--probe` ELF, retain the
fault, timeout, and `--stack` fixtures, and select
`tools/arm64_native_call_markers.json` in the QEMU harness. A default kernel
does not compile the private ARM dispatch proof or execute any supplied
fixture. These are QEMU tests, not claims of normal ARM OS processes,
complete syscall availability, or physical hardware support.
