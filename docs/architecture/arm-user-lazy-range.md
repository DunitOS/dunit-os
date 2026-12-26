# Green Tea ARM64 sparse range protection and owner retention

This private address-space extension builds directly on the real demand-zero
and retained/borrowed backing mechanisms. No public anonymous mmap policy,
syscall, capability, shared-memory rights, x86 descriptor, or SMP/scheduler
behavior changes. It permits changing intended access of frame-less pages
without materializing data backing.

## Exact permission and lifetime rules

* On the supported ARMv8-A 4 KiB descriptor regime, a frame-less lazy
  reservation may now be inaccessible: software bits 57 and 56 set, no PA,
  V=0. This differs from a retained backed PROT_NONE PTE, which has a PA
  and software bit 56 (and bit 55 if borrowed); it also differs from the
  completely absent zero guard/hole. Lazy reservation initial admission
  remains explicitly RO/RW/NX. Protect may change its intended data access
  between RO, RW and NoAccess, but cannot create an executable lazy page.
* Genuine lower-EL data translation fault resolution requires an admitted
  RO/RW reservation and an allowed read/write direction. NoAccess is denied
  for both directions in the address-space owner and in the native mapper.
  Neither protection nor user copy allocates a page for a frame-less leaf.
  Restoration marks the reservation for subsequent real demand resolution.
* `protect_region` validates the complete occupied interval, including
  native descriptor state, actual backing pin, guard/stack bounds, borrowed
  maximum access and absence of any lazy RX target. Executable cache
  maintenance (backed owned leaves only) runs before the first descriptor
  edit. A rejected request leaves any otherwise-valid prefix unchanged.
  Commit allocates nothing. Backed leaves retain their exact PA/owner while
  BBM and TLBI retire valid translations. For a frame-less descriptor,
  permission-only edits leave both previous and new descriptors invalid;
  there is no valid cached leaf to retire. Stores are ordered, and an
  eventual resolution and root selection still invalidate translations.
* Borrowed-page pin metadata is sorted by VA, permitting binary search for
  ownership checks rather than a linear pin-list scan per page. Insertion
  reserves metadata and retains the actual immutable backing Arc before
  descriptor publication. Range retirement preflights the entire occupied
  span, retires every translation, then does a single stable compaction of
  pin metadata. This means no early last-owner release during a mixed range
  unmap, no repeated shifting of pins, and unrelated pins survive the batch.
  Root destruction still retires all translations and table frames before
  dropping retained pins.
* The protected stack/guard and 32 MiB transaction length bound remain.
  These are private boot-CPU ownership mechanisms. No new public mmap
  address allocation or concurrent process/SMP invalidation claim.

## Verification

Native boot reserves the maximum bounded interval: 8192 pages / 32 MiB at a
2 MiB-aligned VA. Actual common PMM accounting proves exactly 18 intermediate
table frames (16 lowest-level tables and two upper levels), zero data
frames. Every page is occupied but has no output PA. The complete interval
can move to frame-less NoAccess without allocating memory; hardware AT
checks deny both access types. Two sparse touches allocate exactly two
normal frames, with actual distinct PA, zero data and RO/RW hardware
permission checks. Rejecting RX and out-of-range/unmapped suffix requests
preserves the valid owned prefix. A mixed present/reserved RO change
preserves physical contents, no new data allocation, then complete range
unmap returns every frame exactly.

A second actual native range has a private owned page, a lazy reservation,
RO/RW borrowed aliases to the same physical owner, and an existing backed
PROT_NONE page. Shared pins are deliberately admitted out of VA order, with
an unrelated third alias outside the protected range. Mixed NoAccess and
RO restoration make no data allocation, preserve backed physical identity,
keep frame-less pages unallocated, and retain every real shared owner pin.
A borrowed RO ceiling, guard and absent suffix reject before touching a
valid earlier prefix. Batch unmap releases only the two retired aliases;
actual AT and byte readback prove the outside alias remains live. Root
retirement releases the final pin and exact PMM balance.

The private real external AArch64 SDK load/store ELF additionally performs
four scoped EL0 trials with actual ESR/FAR, pure translation fault admission
and same-PC continuation. Inaccessible frame-less and downgraded RO-write
faults terminate with no resolution or resumed instruction; restored RO/RW
reservations allocate only when that actual instruction first accesses them,
verify zero/stored byte, and exit through real SVC. Common lifecycle and
exact PMM retirement are checked. The previous actual OOM and backing-pin
proofs continue unchanged. No general native task scheduler is asserted.
