# Native saved user context boundary

Green Tea shares user PC/SP bookkeeping and raw native result placement via
`task_context::UserControlContext` and `UserLocation`. The common nonzero
entry/stack test preserves the existing x86 runnable-admission predicate. It
is **not** address validation, privilege, task ownership, or a scheduler
lease: those checks remain at their existing call sites.

The x86 `CpuContext` (144 bytes), `InterruptFrame` (176 bytes) and 16-byte
aligned FXSAVE buffer (512 bytes) now live in `arch/x86_64/user_context.rs`.
The existing `process::CpuContext`, `process::FpuState` and
`interrupts::InterruptFrame` types remain compatibility reexports. One actual
register snapshot function is used for timer preemption, remote reschedule
handback and synchronous fault signal delivery, without changing their
admission/queue/lease logic. The FXSAVE buffer retains its exact FINIT defaults
and Arc pin/lease ownership; mutable access, snapshot, reset and replacement
remain unsafe and require the owning task's existing execution admission.
This does not treat the ARM SIMD frame as an x86 FXSAVE buffer.

ELF/thread preparation and ordinary runnable/dispatch admission consume the
shared location methods on x86. Native wait restart is still x86-specific;
only its already-decided raw result register write uses the common interface.
The ARM `ExceptionFrame` is still the actual 832-byte integer/SIMD/TLS saving
area used by EL1 vectors, not a fake process. It uses the same location
interface in its private EL0 operator: new entry initialization, actual
PC/SP range/alignment checks before ERET and the unsupported SVC ENOSYS
result bit transfer. Exception status/ESR decoding, protocol call envelope,
architecture alignment and actual execution ownership stay separate. ARM
process admission, scheduler and native syscall services are not qualified
by this extraction.

The old x86 entry assembly equivalence tests compile these moved actual
register definitions and retain exact code/digest/relocation checks. The
host IRQ progress test uses the real snapshot implementation, and separate
cross-context tests validate full GPR/PC/SP/RFLAGS capture, exact frame sizes,
result-register isolation and independent x86 FPU storage. No public Dunit
syscall ABI or private return-to-HAL sentinel changed.

## Hardware admission ownership

`execution_admission::Admission` is the shared CPU/generation state machine for
one register/backing owner: Reserved → Active → Returned. It cannot release an
active hardware context; stale tickets and wrong-CPU entry cannot reuse it.
The x86 `process::execution::State` delegates only that metadata to it; its
registry lock, Arc identity, group cancellation/finalization fences and
scheduler publication remain unchanged. Tickets are scoped to their owner's
record and are not globally unique task handles. The production x86 Lease
continues to verify the pinned registry object and be non-Send.

ARM uses the same state around the actual private `run_el0` transition. The
admitted boot MPIDR resolves to the existing one logical slot; a failed
privileged control readback releases only a Reserved ticket, and no lock
crosses ERET or exception handling. The assembly continuation pointer remains
architecture-owned. The Rust admission is released only after the actual
boot translation root, cleared continuation and original boot CPU are
verified. This is hardware ownership, not an ARM PID registry, scheduler,
parallel task execution or general syscall policy. Host tests exercise the
common state directly and the existing contended x86 registry/Lease paths.

## Opt-in private ARM EL0 evidence

The normal CrossArchitecture bootstrap job continues to boot its ordinary
Minimal archive with the default kernel. A separate manual workflow input,
`arm_el0_evidence: true`, compiles the opt-in `arm-el0-probe` kernel and the
feature-disabled default kernel, plus external native `libdunit` test ELFs
for SVC, known/unknown ENOSYS, the isolated UART fault, watchdog, initial
stack, ClockGetTime, VFS Read and private unmounted MemFS Write. The Read
fixture uses a real one-file DUNITRD1 root archive, verified for exact 64-byte
payload. Write checks committed bytes, no partial mutation and closed private
handles without modifying or granting write access to this mounted root.
These fixtures are never installed or included in normal Minimal. The same local check runs with:

```sh
python3 tools/test_arm64_el0_evidence.py
python3 tools/arm64_el0_evidence.py --out-dir build/private-arm-evidence-run
```

Each disposable ESP is checked by extracting the actual EFI/kernel/module
bytes and exact module labels. Except for the kernel, both ESPs must carry
identical members, including the root archive and its tagged paths; the
default ELF must not contain the private assembly entry or continuation
symbol. The official QEMU harness replays both GICv2 and
GICv3 for both kernels. The default receives the private modules but must
complete normal boot without any EL0 execution marker, including the later
serial transcript after its readiness marker. The private kernel must
complete the full service/exception/reentry/reclaim fixture proof, including
ClockGetTime, Read with actual descriptor/backing reclamation, and Write with
private handles closed and mounted root unchanged. Both kernels
verify normal VFS/immutable archive handling and explicit one-file/zero-ELF
counts. The private common runnable queue must report exactly eight retired
observations once (seven external ELFs plus a deliberate SVC reentry), with
FIFO and stale-generation rejection; the default must report no such queue.

The `arm64-el0-private-evidence.zip` contains exact source/input hashes,
toolchain and firmware provenance, media member hashes, marker definitions,
host checks, build logs and captured QEMU UART/results. It is an opt-in
mechanism test, not a production ARM release, hardware report, normal userspace session or
ARM scheduler acceptance.
