# Common user range transactions

This tranche extends `user_vm.rs` with checked, aligned half-open ranges,
mapping occupancy and frame ownership classification, coverage requirements,
exact successful-prefix rollback, and checked changed-page accounting. The
x86 and ARM owners use this code, but hardware page-table formats and frame
retirement are not conflated.

## x86 behavior is preserved

The existing process eager anonymous map, including the guard and
non-present PROT_NONE policy, now invokes AddressSpace's owned-range
population transaction. Shared VM mapping invokes the borrowed-range
transaction; the external shared frame pin remains the owner. A failure
after installing pages hands exactly that successful prefix back to the
same pre-existing native range/single-page unmap paths. The failed page
itself remains the responsibility of the existing per-page mapper.

The x86 leaf walk still skips empty page-table subtrees. Coverage distinguishes
vacant from occupied, including occupied but not present PROT_NONE mappings.
The PTE software ownership bit classifies physical backing independently
of presence and permissions. Borrowed frames are not returned to the PMM
by the address-space owner. Lazy VMA metadata, guard handling, shared pin
retirement and fixed-map policy remain in the process layer. Protection
changes, deferred reclamation, native TLB shootdown scope, and invalidating
before recycling physical backing remain unchanged. The common change
accounting yields the same no/page/full-root scopes as the old local counter.

## ARM private inactive roots

The ARM bootstrap requires a complete owned normal-RAM range for protection
or unmap, and a complete vacant range for population. Its preflight
distinguishes an absent path from an invalid/foreign descriptor and rejects
mixed ranges before changing any leaf. The guard remains outside mapped
regions and stack access is RW/NX. The early ARM profile intentionally does
not admit PROT_NONE or borrowed user mappings until their real fault and
external pin lifetimes can be supplied; this does not change x86 behavior.

For an RX transition the exclusive inactive root's HHDM write aliases are
cleaned to PoU and the local instruction cache is invalidated before any leaf
is modified. Each changed leaf retains its physical frame, makes the old
descriptor invalid, uses explicit DSB/TLBI/ISB and publishes the new
permission-only descriptor. There is no fallible allocation during commit;
the checked range cannot mutate underneath the single owner. Removing a
range requires full owned coverage before retiring its backing. The boot
root remains active while changes are made, and every later user-root
selection/restoration flushes stage-1 translations.

The native AArch64 proof selects the root before and after each edit and
uses actual EL0 read/write permission translations from EL1. It checks
RW→RO→RX→RW descriptor/permission changes of the same physical pages,
cross-page denied writes, rejection of a mixed mapped/hole range with no
permission or backing changes, unmap translation faults, and exact PMM
reclamation. RX execution itself is not established by AT probes; actual
EL0 execution and exception return have their separate fixture proof.

## Verification

- Host common range tests cover full/vacant/owned coverage, borrowed vs
  owned occupancy, overflow/alignment, the exact prefix rolled back and
  checked invalidation scope. Existing PTE, user-copy, PMM and TLB suites
  retain native-specific contracts.
- Native x86-64 live QEMU executes the existing `vm_test` app with actual
  guard, PROT_NONE and protection faulted children, dense and mixed eager/
  lazy partial unmap/protect, and shared/private frame reclamation. Its new
  borrowed transaction case intentionally collides with a preexisting
  private mapping on the second page and checks the prefix is vacant again,
  the blocker unchanged, the shared backing not aliased and all pins
  returned after closing/unmapping the shared object.
- Native ARM64 QEMU maps/verifies/destroys all four static Minimal ELF
  images through the previous common decoder and additionally proves the
  range permission and rollback checks above. No new public ABI,
  syscall/rights, disk data format, concurrent scheduler or SMP TLB claim.
