# Green Tea: private ARM64 retained and borrowed user mappings

The common VMM admits occupied ranges independently of hardware presence. The
ARM64 private TTBR0 implementation now supports an owned nonpresent leaf in
addition to its existing unmapped guard and RX/R/RW leaves. This is a private
kernel mechanism, not a new syscall, public shared-memory capability, policy,
process scheduler, or SMP address-space claim.

## Descriptor and owner invariants

* AArch64 uses the supported Armv8-A four-level 4 KiB descriptor regime, with
  TCR checked for no LPA2/52-bit descriptor format. Software-use bit 55 marks
  borrowed RAM. A nonpresent leaf encodes only the output physical address and
  software bit 56 (and bit 55 if borrowed); its hardware valid bit is zero.
  A zero leaf is genuinely absent, including the stack guard. Nonpresent is
  **occupied** and therefore cannot be overwritten by a new allocation.
* `UserPageRange` and `MappingState` implement common checked interval and
  ownership preflight on x86_64 and ARM64. The x86 PTE encoding, PROT_NONE
  policy, existing registry references, capabilities, and public ABI remain
  unchanged. `SharedBacking<'pool>` is the common immutable frame owner. It
  retains its allocating PMM and frees its frames only when the last strong
  owner/pin ends. No public raw-PA mapping is introduced.
* Private ARM64 borrowed mappings retain a matching Arc entry for every VA.
  Metadata capacity and the actual pin are acquired before publication. A
  mapped leaf's owner, physical address and pin must agree on every preflight.
  Initial RO or RW permission is a local ceiling; a RO borrower cannot become
  writable, and no borrowed page may become executable. Nonpresent keeps the
  pin and its ceiling. Shared mapped memory remains NX, including kernel-side
  execute denial. A private owned page can move between RO/RW/RX/nonpresent,
  never RWX. Stack guard and RW stack restrictions are unchanged.
* On protection, mixed holes or permission escalation are rejected before
  any leaf changes. EL0 reads/writes and user copies fail on nonpresent
  pages; privileged restoration preserves bytes and physical backing.
  Break-before-make plus barriers/TLBI retire old translations. A root must
  be inactive before changing its leaves. The existing private root switch
  restores the boot TTBR0 and invalidates on every return. A borrowed pin
  is not released until the leaf and its translations are retired. Root
  destruction releases all owned data/table frames but never frees borrowed
  RAM directly; retained pins drop after the entire inactive root is gone.
* This uses the already verified boot CPU ownership model. It is not a
  multi-CPU address-space invalidation or concurrent user-copy protocol.
  Before ordinary process/shared-memory service admission, the wider task,
  pin, scheduling, root retirement, capability and TLB protocols still need
  integration. No ARM scheduler/native desktop support is implied.

Reference: Arm *Armv8-A memory model guide*, translation table descriptors and
software-use bits (`V`/bit 0 clear means an invalid descriptor);
https://developer.arm.com/documentation/101811/0100/.

## Native proof

Default ARM boot uses real AT S1E0R/S1E0W translation checks on retained
nonpresent, guard and borrowed mappings. It tests a real bounded child PMM:
5 data frames, one root, one shared frame. Holding another frame forces an
OOM partway through a missing table chain. No partial descriptor or retained
Arc survives; removal of the held frame allows mapping and eventual exact
reclamation. It also checks mixed owned/borrowed range refusal before
mutating a valid owned prefix, and mixed mapped/unmapped unmap refusal.

Feature `arm-el0-probe` can additionally take a private external **real**
SDK-linked static AArch64 ELF module identified by `dunit-el0-vm-fault`. It is
not a released application or a production syscall surface. The shared
validated static ELF loader loads the fixture; the existing bounded ERET path
enters EL0 and the guest executes an actual byte load/store. The kernel checks
synchronous exception class (lower-EL data abort), FAR, valid FAR indication,
read/write direction, and translation vs write permission fault status.
The real timer watchdog still bounds each slice, and the kernel root is
restored before test handling. The fixture proves:

* nonpresent read and write translation faults, separate guard fault;
* RW store, nonpresent transition, RO restoration with same PA/data, RO store
  permission fault, then unmap and real translation fault;
* two separate roots share the exact owner page, guest store to one is seen
  by guest load in the other, RO write and RX escalation are denied;
* creator drop does not unpin mappings; nonpresent borrower retains its pin;
  unmap/destroy retires final mapping and `Weak` cannot upgrade, with exact
  PMM free bytes restored at test end.

`tools/arm64_el0_probe_image.py --vm-fault ...` adds this optional test module
and `tools/arm64_el0_vm_fault_markers.json` gates the complete native proof.
The normal boot marker suite requires the common ownership and bounded OOM
proof but does not execute this private fixture. x86 regression is the
existing native VM test (initial guard and eager PROT_NONE, mixed eager/lazy,
shared backing and borrowed-prefix rollback, protection and reclamation),
not a substituted host-only model.
