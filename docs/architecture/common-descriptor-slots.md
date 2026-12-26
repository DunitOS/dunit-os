# Common native descriptor slots

`DescriptorSlots<E>` is the authoritative bounded local slot table used
by the actual x86 Process. A `DescriptorSlot` checks the existing maximum
1024 descriptor numbers, and lowest-free selection preserves the former
allocation/error ordering. Every publication installs a fresh opaque
binding identity from the existing u64 Relaxed atomic allocator, including
replacement at the same number. The table cannot lookup global VFS IDs,
infer authority, duplicate a target, or acquire backend locks; replacing
or removing returns an owned prior entry for caller-controlled retirement.
No table Clone is offered and an owning drain remains explicit.

The real native x86 Process continues to own `FdEntry` (target,
shared open-description status, local cloexec, PTY endpoint). dup/dup2,
inherited/transferred descriptors, the existing owner-bound target
restrictions, wake ordering, VFS OwnerRefs, and deferred endpoint/pipe/
socket/wait-set cleanup are preserved. Same-slot dup2 leaves its binding
unchanged as before. WaitSet call snapshots and persistent candidate
probes now resolve the captured slot binding through the common table
under the actual current Process owner before cloning the entry; a later
replacement cannot satisfy an older readiness observation. Local numeric
slots and their generations are not permissions or new public ABI IDs.

The private ARM64 static application scope uses the same lowest-free
allocator and table: slot 0 holds the real mounted readonly VFS open
description pin, slots 1/2 hold actual separately owned unmounted MemFS
write handles. The underlying ledger still owns one real global VFS ref.
Native Read/Write resolve a bound typed target rather than dispatch raw
magic numeric slots; out-of-range or noncanonical 64-bit values, an
unowned slot, or wrong target direction return EBADF, before user copy.
On terminal/failure cleanup the owner detaches all table entries before
closing the actual backend handles and ledger ref. Successful cleanup
verifies the three distinct captured identities are no longer valid.
The kernel still has no generic ARM Process/PID registry or ambient FD
authority. No ARM dup/open/close syscall is newly advertised by this
private qualification.

Host tests fill all 1024 slots, check lowest-free/minimum/full and stale
binding behavior, verify returned displaced owners survive table mutation,
and stress 4000 generations across independent owner tables. The real
DunitFS/OwnerRefs host exercise uses two actual open descriptions,
demonstrates dup's shared cursor with distinct slot generations, retains
the old pin through numeric namespace retirement, replaces a slot and
rejects its stale identity, and closes all refs. Existing native x86
process resource and wait scope regressions remain expected gates.

The native ARM scope fixture is a real external SDK-linked static ELF
loaded from the mounted immutable archive, not embedded opcodes. It
tries wrong-direction output/input descriptors, absent/global-looking
and overflowing slot numbers, validates EBADF/no partial copy and no
unauthorized output, reads actual input through slot 0, maps real RW
memory and writes distinct actual stdout/stderr. Host markers compare
captured bytes, expected Exit(0), checked bindings and real reclaim.
The unchanged ordinary calc and fsck_dunit static jobs must continue to
use the same table, including fsck's legitimate nonzero verdicts.
