# AArch64: bounded AP-owned break-before-make and BSP broadcast TLBI

The default-off `arm-secondary-tlbi-probe` extends the generation-tagged
private mailbox qualification, not the public task or IPI ABI. Every
participating AP owns two additional normal-RAM data frames (old/new,
different sentinels), its private high-half translation hierarchy, and
one dedicated EL1 read-only/NX, EL0-denied probe leaf. Only this
explicit fixed probe has a writeable NX control alias to its validated
L3 table frame. The alias's cacheability and shareability match the
actual private TTBR1 table-walk regime. Its slot and exact old/new leaf
descriptors come from the already checked inactive-root builder. It is
not an arbitrary application-accessible page-table interface.

The BSP cleans the inactive table hierarchy and discards its clean
bootstrap HHDM alias to the table frame before publication. No BSP
remote page-table edit or live HHDM table inspection is admitted.
The AP changes only its own probe slot. Generations are hardware
directed SGI1 command/reply barriers, with per-AP coherent Release/
Acquire publication and prevalidated generation and cookie.

1. Each AP performs a genuine load from the old probe frame and AT
   witnesses its exact PA and EL1-write/EL0-read denial. It checks its
   actual slot, stores an invalid descriptor (break), executes DSB SY,
   then publishes generation-1 ACK.
2. After every ACK, BSP executes DSB SY, TLBI VMALLE1IS, DSB SY, ISB.
   This is actual inner-shareable broadcast invalidation, not an AP-local
   substitute. BSP publishes generation 2 only afterward. Each AP's
   fixed load through the broken mapping must execute an actual data
   abort. The private EL1 trap recognizes only the exact expected load
   PC, current-EL Data Abort EC, translation-fault FSC, EL1h state,
   FAR equal to the probe VA, and authorized in-flight stage. It records
   the hardware ESR/FAR and resumes only at that fixed load's successor.
   A stale successful load, wrong fault, or unrelated trap fails the
   probe. After the fault the AP stores the already validated new
   descriptor (make), DSB SY and ISB, then ACKs generation 2.
3. The BSP issues the same conservative broadcast barrier before
   generation 3; every AP loads the distinct new sentinel, validates
   the new PA and denied write/user permissions, and publishes ACK.

Each AP ultimately cleans the local control alias to PoC before
disabling translation/cache and invoking PSCI CPU_OFF. The BSP still
retains every old/new data frame and all private table frames until
strict firmware OFF. It then invalidates its clean HHDM alias, observes
the actual returned leaf (only exact old, invalid, or exact new are
admitted), and restores the original bookkeeping leaf solely for
normal owner retirement. Unknown descriptors or unconfirmed power state
retain resources and fail closed. Positive qualification requires the
actual returned descriptor to equal the new leaf.

A negative two-AP cancellation executes the real first generation,
broadcasts TLBI, deliberately withholds the make command, and waits
for each actual architectural-counter timeout. Both PEs must return
OFF with one ACK, no make or expected-fault activity, raw invalid
descriptor observed by the BSP, and exact group PMM reclamation.
Earlier prelaunch multi-job OOM, duplicate-generation replay and
withheld first SGI remain separate hardware tests.

Native QEMU virt PASS covers GICv2/4 CPU (three simultaneous APs) and
GICv3/8 CPU (seven); each AP genuinely reports level-3 current-EL
translation fault ESR 0x96000007, FAR 0xffff800000040000 and distinct
old/new physical frames. This establishes that the implemented
bounded BBM/broadcast sequence runs and is followed by actual fault/new
access witnesses; a TLB entry could naturally be evicted, so it does
not assert that a stale entry necessarily would persist without
TLBI. The inner-shareable broadcast domain is the actually tested
virtual machine, not a physical phone or multi-socket topology.
The second broad invalidation is conservative; the design does not
depend on caching invalid descriptors.

Reference: [Arm Learn the Architecture: Memory management, section 8.1](https://developer.arm.com/-/media/Arm%20Developer%20Community/PDF/Learn%20the%20Architecture/LearnTheArchitecture-MemoryManagement-101811_0100_00_en.pdf#page=22)
describes the inner-shareable broadcast TLB invalidation scope and
translation-table update barrier sequence.

No production AP scheduler, task migration, general distributed page
table editing, arbitrary IPI command or shared heap is admitted.
