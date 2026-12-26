# Shared native ClockGetTime

The first synchronous service qualified through the shared ARM native call
boundary is the existing ClockGetTime syscall (ID 76). Both the x86 production
match and the **private** AArch64 EL0 test dispatch call
`kernel/src/native_services.rs`. There is no second clock implementation,
numeric ID, invented epoch, or fake process. The common service validates the
clock selector, checks the numeric destination range, samples the existing
kernel monotonic/realtime backend, serializes the same two little-endian u64
words, and delegates a checked mapped write to the real address-space owner.

The x86 wrapper retains the pre-existing validated range and pinned user-copy
path and exact error precedence. ARM's private test uses the real detached
`UserAddressSpace`, its architecture-specific lower bound, and checked physical
RAM copying while its root is inactive. It never directly accesses user
pointers through the boot root. The full span must be writable before copying
so a cross-page fault cannot alter a valid first page.

The actual ARM generic counter is initialized by the shared hardware clock
backend before this qualification. CLOCK_MONOTONIC therefore reads real
elapsed time; absence of validated UTC metadata means CLOCK_REALTIME returns
EOPNOTSUPP, not a fabricated epoch. Invalid selectors return EINVAL and
invalid destination ranges or mapped access return the actual checked-copy
error. No capability/FD ownership, seat, process, wait or scheduler rule is
changed or duplicated.

Host `tools/test_clock_service.rs` tests the real service module using
deterministic host-only time inputs: exact output/readback, time source
selection, numeric range/error precedence, unavailable UTC, mapped write
failure, and no fabricated result. The existing actual user-pointer host
suite is independently retained, as is the shared clock calculation suite.

## Native qualification

Build the external, real libdunit fixture:

    CARGO_TARGET_DIR=build/clock-fixture-target cargo rustc --locked --release \
      --manifest-path tools/fixtures/arm64_clock_service/Cargo.toml \
      --target aarch64-unknown-none-softfloat -Z build-std=core,alloc \
      -Z build-std-features=compiler-builtins-mem -- \
      -C link-arg=-z -C link-arg=max-page-size=0x1000 \
      -C link-arg=-z -C link-arg=noexecstack

Pass the resulting `arm64_clock_service` ELF as the optional `--clock` module
to `tools/arm64_el0_probe_image.py`, together with the existing native call,
fault, timeout and initial stack ELF fixtures. Select
`tools/arm64_clock_service_markers.json` in the existing QEMU harness.
The user program verifies two actual returned timestamps (one unaligned)
advance with normalized nanoseconds, unchanged neighboring bytes, invalid ID
EINVAL, absent UTC EOPNOTSUPP, and EFAULT on null, overflow, executable
read-only and write-crosses-unmapped-page addresses. Its last aligned BSS page
contains a sentinel that must remain unchanged after the rejected cross-page
copy. Exit(44) is accepted only from this fixture after all eight service
results match the expected aggregate counts. The earlier ELF entry,
unsupported ABI, fault, timer watchdog, stack and full PMM reclaim probes
remain required.

The opt-in ARM harness alone admits ClockGetTime for this external proof; a
default kernel does not execute this or any supplied private ELF. This is
genuine common-service execution through QEMU EL0, not ordinary ARM process
admission, a complete ARM syscall dispatcher, physical hardware qualification
or a claim that AbiQuery or other services are available.
