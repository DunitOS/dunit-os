# Common Green Tea user VMM boundary

The first shared VMM layer is the actual architecture-neutral
`kernel/src/memory/user_vm.rs`, used by x86-64 AddressSpace, its range walker
and pinned syscall user-copy view, and AArch64 UserAddressSpace. It supplies
checked 4 KiB page/byte spans, the exclusive 47-bit user ceiling, leaf
geometry admission (including non-global mappings), and the common
present/user/write/execute permission predicate. It is not a second VM,
a hardware page-table format, a pin, or an authorizer of physical backing.

Existing policies are explicit:

- x86 lookup and aligned range traversal permit zero and empty boundary
  traversals; individual page map, replace, protect and unmap exclude page
  zero. x86 raw process mapping still rejects global pages exactly as before.
  The existing boot-only active-root path retains its separate contract.
- ARM bootstrap maps only above its low privileged MMIO window, reserves
  the stack guard, and constructs exactly R, RW/NX or RX/PXN user leaves.
  It also validates the full physical output address against the actual
  CPU translation regime. This stricter early profile is not an implicit
  change to x86's mmap/mprotect or syscall pointer-length policies.
- Shared user-span iteration checks every spanned page, never wraps and
  never invents a page for an empty length. x86 retains its existing syscall
  length/range checks before pinning and its empty-buffer convention;
  ARM uses its existing stricter lower bound before copying through HHDM.
- The common permission view describes present, user-accessible, writable,
  executable bits separately; x86's PROT_NONE and existing caller-level
  W^X rules remain unchanged. Actual hardware encoding and protection
  changes remain the architecture owner's responsibility.

Both native VMMs now use the same PMM `PendingMappingFrame` reservation to
own newly allocated data backing until a mapping accepts ownership. A
failed map returns that data frame automatically. Successful transfer
disarms the reservation; the address-space owner then retires the frame
with its native TLB protocol. Borrowed x86 mappings, deferred retirement,
software-owned PTE bits, cache reclaim, and ARM missing-table/range rollback
are deliberately unchanged. This first layer does not change x86's
intermediate-table allocation failure behavior.

Do not force a common hardware walker yet. x86 shares the kernel half of
each PML4, supports borrowed/file-backed and non-present leaves, publishes
atomic PTEs and retires frames after cross-CPU shootdowns. ARM owns separate
TTBR0 user roots, still depends on the boot TTBR1/HHDM and an explicit
single-owner/exception-root protocol. A common mapping object can replace
those architecture-specific owners only after publication, physical
ownership, non-present/borrowed mappings, protection edits, active-root
lifetimes and SMP TLB retirement have equivalent tested semantics.

Verification: existing x86 PTE/canonical-half, user-copy pin/lifetime and
physical-frame stress tests now compile and exercise the shared helper and
lease. The exhaustive small boundary and permission truth tables in
`tools/test_user_vm.py` exercise the old x86 predicates and ARM byte spans.
The native AArch64 archive probe again maps, verifies and destroys all
four real static executable images, selects isolated roots, and proves
actual read/write permissions and OOM rollback. No new public syscall,
right, device privilege, ABI wire format or disk format is introduced.
