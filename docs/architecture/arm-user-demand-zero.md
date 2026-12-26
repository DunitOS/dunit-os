# Green Tea ARM64 private demand-zero milestone

This extends the private ARM64 address-space owner. It adds no public syscall,
capability, anonymous mmap policy, general abort handler, SMP or scheduler.
The existing x86 leaf descriptors and x86 eager/lazy mmap behavior are unchanged.

## Ownership and permission boundaries

* On the supported Armv8-A four-level 4 KiB descriptor regime, a lazy leaf
  has V=0, no physical address, and only software-use bit 57 (reservation)
  plus optional bit 58 (eventual RW/NX). The subsequent mixed-range
  protection milestone additionally admits bit 56 plus bit 57 (frame-less
  inaccessible reservation). `MappingState::Reserved` is shared
  geometry/accounting, not a physical frame owner. It differs both from a
  zero/absent leaf (including the stack guard) and a backed PROT_NONE PTE
  (retained PA/owned or borrowed). `Mapped` and `Owned` requirements are
  unchanged; explicit `Occupied` retirement accepts frame-less reservations.
* `reserve_lazy_region` is bounded and excludes the fixed stack/guard,
  RX and PROT_NONE admission. No data frame is allocated when reserving.
  Intermediate page-table frames are real; on OOM the unpublished chain
  and successfully reserved prefix are rolled back. Eager mapping may
  never overwrite a reservation, and checked user copies cannot access it.
  The subsequent mixed-range protection milestone supports changing a
  frame-less reservation's RO/RW/NoAccess intended permission without
  materializing it. Explicit unmap/destroy retires mixed
  owned, borrowed and frame-less leaves without freeing a nonexistent PA.
* `resolve_lazy_fault` uses trusted exception registers *after* restoring
  the boot root. It accepts only AArch64 EL0t lower Data Abort with a valid
  FAR, translation DFSC, IL set, no table-walk/external/cache-maintenance
  abort and the appropriate read/write direction. No instruction abort,
  permission fault or write to an RO reservation is repaired. It resolves
  only the actual private root's reservation, never a guard, vacant hole,
  backed PROT_NONE or foreign page. Root must be inactive and exclusively
  owned. No task receives a fabricated PC, return value, or memory grant.
* Resolution allocates one zeroed frame using the common PMM lease. Only
  successful exact descriptor publication transfers frame ownership. DSB,
  TLBI and ISB retire stale invalid translation walks; re-entry uses the
  existing root switch with full TLB invalidation. An OOM keeps the original
  invalid reservation unchanged. The caller must not resume a failed fault.
  No DMA, executable zero-fill alias, public permission escalation or
  concurrent/SMP fault-resolution guarantee is implied.

## Proofs

Default native boot uses the actual ARM MMU and AT S1E0R/S1E0W; two roots
reserve data without allocating frames. It confirms real AT translation
faults before resolution, distinct zeroed physical frames and permissions
on resolution, independent writes, mixed reservation/backed retirement,
foreign/guard/permission failure and exact PMM balance. A constrained PMM
uses five real frames: reservation across a 2 MiB boundary fails after a
successful prefix, rolls back, then first-touch allocation with no frames
available retains the reservation. Explicit test-only release of a held
frame enables later resolution and exact reclamation. This uses synthetic
exception register input only for the pre-entry ownership proof.

The private `arm-el0-probe` boot with external module `dunit-el0-vm-fault`
reuses the existing real SDK-linked Rust ELF: its actual EL0 `ldrb`/`strb`
accesses trap. Each scoped execution holds common Returned admission while
validating actual ESR/DFSC/FAR/WnR and the executable PC/valid stack. On
successful allowed first touch, the same architectural frame resumes with
unchanged faulting ELR and no emulation. The guest verifies zero-filled read
or stored byte and exits via real SVC. Read-only write, absent guard, backed
nonpresent and vacant-hole faults terminate without continuation. A seventh
trial holds all free frames in a bounded 64-frame child PMM; a *real EL0
store fault* is not resolved, reservation is unchanged and the scope
terminates with zero resumes. The actual held frames/user root are reclaimed
before common cleanup-fence retirement. All roots restore exact free PMM
bytes; previous native pin and lifecycle tests still run unchanged.

The private fixture is an experimental kernel-mechanism test, not a general
user application scheduler or an automatic public mmap demand-fault policy.
