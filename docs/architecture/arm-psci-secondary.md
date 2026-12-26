# Green Tea ARM64 PSCI secondary hardware qualification

The default kernel validates firmware CPU topology and reports it, but retains
a single admitted BSP, allocator slot and runtime. Feature
`arm-secondary-probe` is an opt-in bounded hardware qualification, not an ARM
SMP scheduler or application dispatch. It adds no public syscall, capability,
wire format, storage format or privilege policy. The physical secondary
trampoline is `global_asm!` in the same no_std Rust kernel image, not a second
kernel or a C/NASM boot component.

## Topology and firmware admission

* The validated Limine FDT supplies direct `/cpus` nodes, exact 1- or 2-cell
  MPIDR affinity IDs and enabled CPU status. IDs must be unique, fit the
  architecture affinity mask, include the actual BSP, and number at most
  eight. Each enabled non-BSP CPU must advertise the PSCI enable method.
  The root `psci` compatible must cover PSCI 0.2 or 1.0, with exact HVC or
  SMC conduit. Absent/malformed/unsupported topology is diagnosed; the
  ordinary kernel remains BSP-only. The opt-in proof fails closed if
  firmware cannot authorize the planned secondaries.
* The BSP calls the firmware's actual PSCI_VERSION and, on PSCI >=1.0,
  PSCI_FEATURES for CPU_ON, CPU_OFF and AFFINITY_INFO. The actual BSP must
  report ON; a chosen secondary must be OFF before submission. The AP entry
  physical address is derived from the linked kernel text via real AT, and
  all entry pages must be privileged read-only, non-user mappings backed
  by Limine executable/module memory. No hardcoded CPU number, copied
  firmware routine, or fabricated remote CPU result is used.
* CPU_ON is asynchronous. A stale OFF immediately after acceptance is not
  evidence of retirement. The BSP must observe ON or ON_PENDING and then
  actual OFF before inspecting/reclaiming the payload. Unknown state or
  missed/timeout transition fails closed: the reserved pages are held and
  startup stops rather than reusing a potentially live PE's stack. This
  explicitly protects against the initial QEMU asynchronous stale-OFF
  observation found during native verification.

## Isolated physical secondary lifecycle

PSCI specifies the initial return exception level, AArch64 context ID in x0,
masked asynchronous exceptions and disabled stage-1 MMU and instruction/data
caches. The BSP reserves two real common-PMM frames for each **sequential**
secondary trial, validates the writable HHDM span and cleans it to the point
of coherency. It does not access these physical payload pages again until
firmware has confirmed the PE is OFF.

The linked position-independent physical entry checks actual CurrentEL=EL1,
SCTLR M/C/I off, little-endian state, context magic, exact MPIDR affinity,
stack-top geometry and TPIDR_EL1. It uses its own physically reserved stack
and CPU-local context, verifies stack push/pop readback, and installs its
own local physical exception vectors; an unexpected exception records its
actual syndrome and faults closed. It never uses the BSP vectors, allocator,
PMM, scheduler, virtual addresses or logs, and it cannot execute arbitrary
Rust kernel code while MMU is disabled.

GICv2 setup touches only the selected PE's banked local PPI register and
GICC interface after the BSP configures global distribution. GICv3 locates
the correct redistributor by real GICR_TYPER affinity and Last, with guarded
read-only temporary mappings in the BSP. The firmware region, exact MMIO
pages, bounds and non-VLPIS geometry are checked. The AP configures only its
local redistributor/ICC interface; no global distribution, SPI or BSP timer
routing is rewritten. Both variants validate the firmware-described virtual
timer PPI and enable readback. The target PE programs a real 20 ms one-shot,
reads the actual GIC acknowledge token from its own interface while exceptions
remain masked, checks timer ISTATUS, stops it, and performs EOI with the exact
token. It masks the local PPI and disables its CPU interface; on GICv3 it also
returns the redistributor to sleep. This is native polled hardware ACK/EOI,
not a claim of AP interrupt-handler dispatch.

The secondary commits affinity, actual stack/TPIDR, timer and acknowledge
readbacks and completion cookie into its exclusive physical context and
calls real PSCI CPU_OFF. Successful CPU_OFF never returns. The BSP requires
its strict observed power transition then invalidates clean HHDM aliases,
reads the physical witness, verifies all facts, and reclaims stack/context
only when the PE is confirmed OFF. Every trial and the whole sequence check
exact free PMM bytes. No live secondary remains in the normal kernel or
retains ownership of a freed frame. BSP timer/clock/deadline/wait tests run
after the sequence to detect disturbance of the normal boot CPU.

Primary references: Arm PSCI DEN0022E, especially §§5.5–5.7 and 6.4–6.4.3,
https://documentation-service.arm.com/static/640f584656ea36189d4e94a4;
QEMU virt machine documentation,
https://www.qemu.org/docs/master/system/arm/virt.html. The HVC path has real
QEMU virt/AAVMF proof; the SMC conduit is recognized by the firmware decoder
but is not a physical-device compatibility claim. Secure/multi-region or
unsupported GIC topology is not silently accepted.

## Verification

`tools/test_arm_smp_dt.py` exercises the actual FDT decoder (valid 32/64-bit
IDs, HVC/SMC selection, disabled CPU, duplicate/missing/invalid CPU, bounds,
unsupported enable method, malformed PSCI) and the stale-OFF transition
refusal. The default real kernel emits topology with no AP execution;
`tools/arm64_boot_markers.json` gates actual topology discovery. Build the
opt-in feature with the current kernel Cargo package target
`aarch64-unknown-none --features arm-secondary-probe`, link the normal
`kernel/linker.ld`, and use the standard `tools/arm64_boot_image.py` and
`tools/qemu_test.py --arch aarch64 --uefi --qemu-arg=-smp --qemu-arg=4`
with `tools/arm64_secondary_markers.json`. That suite requires three actual
CPU_ON/CPU_OFF and timer witnesses plus full prior BSP boot proofs; it
rejects `[ARM-SECONDARY-FAIL]`. The bounded eight-CPU GICv3 variant can gate
seven actual affinity markers and the exact `powered on/off=7` summary.

This qualification boots and parks secondary CPUs **sequentially**, with
MMU/cache disabled on each AP. It does not admit multiple live normal
kernel CPUs, per-CPU high-half stacks/translation roots, AP cross-core IPI,
application scheduling, AP allocator access, concurrent TLB invalidation or
physical phone support. Those require subsequent explicit ownership and
real multi-CPU runtime testing; this proof must not be used to claim them.
