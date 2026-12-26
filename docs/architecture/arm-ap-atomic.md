# AArch64: bounded shared Rust CAS contention across real APs

The default-off `arm-secondary-atomic-probe` extends the prior actual
private AP high-half Rust service, asynchronous IRQ, and BBM proof.
It exercises real concurrent atomic read-modify-write on one coherent
owned RAM page, not the general physical allocator, shared kernel heap,
scheduler, production task dispatch, or a physical phone.

The BSP reserves one dedicated PMM frame and maps an EL1 RW/NX,
EL0-denied Normal-WBWA inner-shareable alias. It initializes the
atomic state through that alias after discarding its initial HHDM
alias. Each independently rooted AP borrows the same physical frame
at a fixed high VA with matching attributes, verifies real AT
translation/rights, and keeps its per-AP stack/context separate.
The owner retains the frame and BSP alias until every submitted PE
is authoritatively OFF and its private root is retired. Neither a
timing assumption nor an AP-local failure authorizes release.

During the real first-generation SGI mailbox command, each AP calls
the separate bounded no_std Rust atomic leaf. It must load counter=0
before publishing its unique arrival bit. No AP can attempt the
first CAS until the complete arrival mask is acquired. Therefore
exactly one genuine CAS of 0->1 wins; every other AP must observe
a real nonzero returned value from its initial CAS, not merely an
LL/SC spurious failure. Bounded weak-CAS retries then claim unique
tickets 0..peer_count-1. Separate atomic winner/loser masks, unique
ticket mask and done mask are checked. The rendezvous has an actual
architectural-counter limit and finite loop/CAS budgets. No AP
executes a general lock, PMM transaction, or shared allocator.
It returns a fixed 32-byte result (ticket, stale flag, retry count
and actual callee PC) to its own stack. BSP validates per-AP
identity, actual mapping checks, real call, ticket uniqueness,
winner/loser and final shared page state; each peer subsequently
passes the remaining mailbox/BBM/async IRQ/its timer proof.

A private AP cleans its coherent group-page alias to PoC without
live invalidation of other APs' lines before disabling caches and
powering off. The BSP accesses only its matching alias until all
peers are OFF. Successful retirement first removes private roots,
then the BSP alias and the shared frame, and verifies the original
global PMM balance.

Negative qualifications:
* A real one-frame child PMM admits the shared frame/active BSP alias
  but no AP arena. No CPU_ON or shared command is submitted, shared
  atomic state untouched, exact child/global reclamation.
* Two real PEs reach ON/ready; only one receives generation 1 and
  calls the actual Rust atomic leaf. It publishes arrival and times
  out waiting for the missing peer, before any ticket CAS. The
  sibling independently times out waiting for SGI. Both must be
  confirmed OFF, with no tickets/winner/loser/done/counter and exact
  shared/private owner retirement. Any unknown power state retains
  the group page, alias, roots and arenas.
* Earlier hardware replay, withheld SGI and broken-leaf cancellation
  remain separate proofs.

Native QEMU virt PASS covers GICv2/4 CPUs (three APs, one real winner
and two genuine stale losers), and GICv3/8 CPUs (seven APs, one winner
and six genuine stale losers). Every AP reports distinct ticket
and actual Rust callee PC 0xffff800000060200 in the final linked layout. Shared mask/counter and
owned context evidence are checked against each other, not inferred
from serial print counts.

The same Rust algorithm's host test uses real concurrent host
threads and tests missing peer and invalid/repeated admission.
The actual linked isolated section is 812 bytes with two reviewed
Rust leaf symbols (96-byte command service, 716-byte CAS service),
including 6 LDAXR/6 STLXR sites and actual CNTVCT reads. No external
calls/relocations, global data, stack spills or callee-saved-register
clobbers occur; atomic access uses the shared base x0 plus only its
six bounded fields, and successful output stores use x4 plus offsets
0 and 16. The exact reviewed machine-code hashes are enforced so
compiler changes need a new review, not automatic acceptance:

```sh
python3 tools/test_arm_secondary_atomic.py
python3 tools/test_arm_secondary_atomic_elf.py build/kernel.elf \
    --objdump /path/to/llvm-objdump
```

This is the bounded real shared-memory concurrency foundation for
future scheduler/allocator work, not permission to run either shared
subsystem on an AP.
