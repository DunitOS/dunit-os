# AArch64: bounded real common child-PMM contention

The default-off `arm-secondary-child-pmm-probe` extends the existing
actual AP-private atomic, IRQ, BBM and no_std Rust service fixtures.
The APs concurrently use **one real bounded child physical allocator**,
not the global kernel allocator, normal shared heap, scheduler, task
migration or production application SMP.

The actual shared Green Tea `FramePool` one-frame bitmap/hint/accounting
transactions are factored into checked `take_one` and `give_one`,
reused by ordinary `PhysicalMemoryManager::alloc_frame/free_frame` and
the private, feature-only bounded weak-lock admission. The existing
SpinLock still owns the bitmap/accounting. Its private weak try-lock
does a single real compare-exchange attempt and never waits internally.
Outer None denotes contention; acquired-lock inner None denotes actual
pool exhaustion. No unbounded lock spinning or fabricated OOM is
admitted by the private AP service. Other public allocator operations,
frame ownership and architecture-neutral PMM contracts are unchanged.

BSP retains a contiguous real PMM arena containing one coherent
control/bitmap page and exactly one real child physical frame per AP.
The actual `PhysicalMemoryManager` object and bitmap pointer are valid
at the same numerical EL1-only low VA in BSP and all AP TTBR0 roots.
The AP-specific child-data aliases are high RW/NX, EL0-denied and
normal-WBWA/inner-shareable, and must pass actual AT checks for every
page. Each AP may write only the frame allocated to it by the actual
child allocator. Initial HHDM aliases are cleaned/discarded before
publication; no live HHDM data or control inspection occurs.

The existing first mailbox generation runs the actual shared Rust CAS
contention. In generation 2, each AP takes one physical frame under
the actual common SpinLock and publishes its unique frame and arrival
bits. It writes and reads a target/frame-specific sentinel through
the actual mapped physical frame and cleans the owned line to PoC.
All peers retain their frames until the complete allocated mask is
acquired. Every AP then independently attempts another allocation:
only acquired-lock real OOM counts. Only after every exhausted bit
is acquired may the peers release their exact physical frames under
the same allocator and publish completion. Candidate mailbox state is
committed only after the actual transaction succeeds. Each waiter,
lock admission and independent cleanup release has a real architectural
counter deadline plus finite iteration limit; no general blocking
lock or allocator call is allowed.

Each AP subsequently passes the remaining real BBM, asynchronous IRQ,
timer and strict PSCI OFF tests. BSP verifies distinct physical frame
addresses in the held child arena, all allocated/exhausted/released
masks, the actual child pool total/free balance through bounded lock
admission, and each actual physical sentinel through the HHDM only
after all APs are OFF. Then it retires the shared control alias and
child arena, the previous coherent atomic page and all private AP
resources. Exact global PMM balance is required. Unknown/corrupted
child ownership or abandoned lock is retained, not freed.

## Actual cancellation, failure and correction

A real two-AP cancellation follows successful gen1 atomic contention.
BSP broadcasts TLBI, sends gen2 to just the first AP, and withholds it
from the sibling. AP0 actually allocates and writes its child frame,
then times out in the missing-peer rendezvous and returns the frame
with its independent bounded cleanup deadline; AP1 independently times
out waiting for SGI. Neither ACKs gen2 or claims successful child OOM.
Only strict OFF allows BSP to verify one allocated/frame/aborted bit,
no exhausted/released success bits, actual sentinel and untouched peer
data frame, full child balance, and exact global reclamation. Earlier
shared-page unpublished OOM, missing atomic peer, mailbox replay, BBM
broken abort and withheld-SGI tests remain separate.

Initial four-core proof succeeded, but actual eight-core contention
exposed a short lock-attempt budget: diagnostic returned allocation
mask 0x77, frame mask 0x3f, zero exhausted/released bits, and only six
of seven child frames free. Qualification failed closed and retained
the unbalanced child arena. The corrected private service uses a finite
larger 2M weak-attempt bound, actual three-second architectural deadline
and a fresh independent 3-second cleanup deadline (and bounded BSP
gen2 wait); it does not switch to unbounded blocking. Subsequent
eight-core retry and both final controller tests passed, including
the real incomplete-child cleanup.

## Verification

Native QEMU virt PASS covers GICv2/4 CPUs (three actual child frame
allocations) and GICv3/8 CPUs (seven), held actual OOM, unique frame
addresses, real sentinel data and exact releases; the final callee
reports actual relocated PC 0xffff8000000609f8. The whole isolated
linked section is 2612 bytes with three exact reviewed RX Rust leaf
symbols, actual common byte-lock LDAXRB/STXRB and STLRB release sites,
checked bitmap load/store and owned data sentinel/clean; no external
calls/relocations. The executable guard requires exact independently
reviewed instruction hashes:

```sh
python3 tools/test_arm_secondary_child_pmm_elf.py build/kernel.elf \
    --objdump /path/to/llvm-objdump
```

The existing common PMM host suite executes 80,000 contended bitmap/
accounting transactions, and a freshly built actual x86_64 BIOS
`vm_test` regression exits zero with borrowed/owned protection,
allocation/rollback, expected page faults and exact VFS cleanup.
This is isolated proof of the actual shared allocator mechanism on
bounded APs, not admission of the global allocator or task scheduler.
