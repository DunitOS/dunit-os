# AArch64: bounded simultaneous secondary CPU qualification

The private, default-off `arm-secondary-fanout-probe` builds on
`arm-secondary-mmu-probe` in the same Green Tea kernel, not on a
second kernel or a scheduler simulation. Its only supported proof
environment is the existing QEMU virt PSCI/GIC path. No physical
phone, ordinary application SMP, or production cross-CPU task dispatch
is qualified by it.

## Ownership and barrier

For each enabled DT secondary (bounded firmware topology, at most
seven peers), the BSP allocates a separate contiguous physical
context, stack, and coherent handshake arena, private temporary
TTBR0/TTBR1 table roots and hierarchy, and one matching privileged
BSP handshake alias. The AP executes immutable entry code, then
validates its own high-half RX PC, RW/NX stack and TPIDR, guard absence
and EL0 denial against actual CPU translations. Each AP uses its own
GIC CPU interface or redistributor; the APs do not enter the BSP
allocator, scheduler, task registry, shared exception vectors or
console.

Every resource is prepared and checked for distinct physical
ownership before the first PSCI CPU_ON. The BSP records each
actual ready cookie via matching Normal-WBWA, inner-shareable aliases
and Acquire/Release ordering, and observes each PE ON via
AFFINITY_INFO. A second all-ON check and complete target-route check
gate the group barrier. Until the first directed SGI, all APs
remain in their bounded hardware-ready wait loops. Each GICv2
target uses a distinct one-hot hardware target mask and expected
sender token; GICv3 uses the firmware-described target affinity.
SGIs are submitted to every target without waiting for any completion.
Each AP actually acknowledges and EOIs SGI1, runs its own one-shot
virtual timer ACK/EOI, disables local delivery, cleans its owned
aliases and returns to the physical context before disabling MMU/cache
and calling CPU_OFF.

The whole group remains owned until each submitted PE is confirmed
OFF after an observed real ON or ON_PENDING transition. An unexpected
transition, timeout or unknown firmware state fails closed: all group
arenas, roots and BSP handshake aliases are retained, even if some
peers stopped. Success and confirmed cancellation retire every alias,
table hierarchy and physical arena exactly once, compare actual AP
translation readbacks to their owners, and check the original PMM
balance. The BSP subsequently runs its usual independent bounded IRQ
and timer tests.

## Failure qualification

* A bounded 20-frame child PMM admits a complete first AP owner but
  cannot prepare the second. Neither power transition is submitted;
  the successful prefix, active BSP alias and every child frame
  must be reclaimed.
* A prearranged two-AP cancellation starts two real PEs, verifies
  distinct owned virtual contexts and the all-ready/ON barrier,
  then deliberately withholds both SGIs. Each AP must hit its own
  architectural-counter deadline, record the timeout (distinct
  from an unexpected interrupt/iteration limit), acknowledge no SGI
  or timer, stop local delivery and power itself OFF. Only actual
  firmware OFF permits reclamation. Both contexts and the group
  PMM balance are checked before the BSP starts the positive fanout.
* A separate existing child-PMM test validates private root-table
  OOM rollback without releasing borrowed code/MMIO pages.

Native proof matrix: AArch64 QEMU virt GICv2 with four CPUs (three
simultaneously ready APs), and GICv3 with eight CPUs (seven); ordinary
default-off BSP-only behavior and the earlier sequential
qualification remain separate. The marker suite checks genuine serial
witnesses, negative failure markers, and the BSP's subsequent bounded
wait queue. Example for the four-CPU variant after building the fixture
kernel and its Limine AArch64 boot disk:

```sh
python3 tools/qemu_test.py --arch aarch64 --disk build/arm64-early.img \
  --uefi --accel tcg --qmp-transport stdio --mem 320M \
  --qemu-arg=-smp --qemu-arg=4 \
  --markers-file tools/arm64_secondary_fanout_markers.json \
  --post-boot-delay 0 --boot-timeout 90 --timeout 150 --json
```

The test is a bounded concurrent hardware qualification, not ordinary
SMP operation. Long-lived per-CPU high-half translation ownership,
production per-CPU interrupt/exception handling, cross-core TLB
shootdown protocol, shared allocator concurrency, scheduler ownership
and task migration need independent proof before admission.
