# Experimental owned volatile workspace policy

Status: **native x86-64 private volatile workspace service candidate**, with
host-tested policy and native QEMU acceptance. It is not installed in the
ambient VFS or exposed as POSIX owner/mode, stat, chmod, identity or Git.

The dedicated host VFS harness includes the unchanged production MemFS and
`kernel/src/fs/owned_workspace.rs` as a private child. The native x86 kernel
also builds that exact policy for the explicit `WorkspaceOp` service. The
policy owns its own actual MemFS backend; it is deliberately not a
`FileSystem` implementation, does not mount in the ambient namespace, and
cannot yield raw descriptors. No other VFS user or legacy VFS/handle path
reaches its contents. All policy operations receive the actual opaque lineage
principal type and one exclusive workspace borrow. Each native root gets a
slot immutably bound to its minted lineage; a registered ordinary descendant
can explicitly admit one workspace, and same-lineage children, threads and
in-place exec retain that slot. System-control processes are denied. A slot
cannot be claimed by an independent lineage, even before first admission.
The last process-slot owner drops the private backend. Host lifetime and
ordinary native QEMU fixtures test these distinct properties.

## Qualified scoped behavior

- Explicit private-root admission, independently bounded workspace instance,
  fixed root owner/mode 0700. No delegation, sharing, system-control override
  or caller-provided identity numbers. Different lineage cannot look up,
  inspect or mutate any object in the workspace.
- Real MemFS regular files/directories. Ownership/mode metadata follows the
  actual backend node identity, not a path side table. Rename keeps identity;
  deletion retires metadata only after backend success; recreation uses a new
  backend node ID. Metadata capacity is reserved before creation.
- Native owner/public two-class data-mode profile. Accept an ordinary 9-bit
  representation only when group bits equal public bits. Reject distinct
  groups, special bits, device objects and regular executable modes; no
  silent set-id or executable metadata. Root is immutable. Different lineage
  remains inadmitted even if a descendant stores public read bits.
- Traversal validates every actual ancestor directory's search permission;
  directory enumeration requires both read and search. Creation, removal and
  rename require actual write+search on each affected parent. Owner-only mode
  changes change subsequent read/write/traversal admissions, rather than only
  returning new metadata. Check and operation occur under the same exclusive
  workspace borrow. Path grammar rejects absolute paths, dot components,
  empty components, NUL, overlong leaf/relative path. Directory rename rejects
  any resulting unaddressable descendant.
- Bounded workspace: 128 live nodes, 4 MiB total actual node bytes including
  unlinked leased nodes, and 256 private open leases. Underlying MemFS per-file
  bound retained. ReadAt/WriteAt use temporary backend handles; descriptors
  retain a stable private handle, never exposed as a raw user token. Native
  regular-file rename with replacement, no-replace publication, unlink and
  inode metadata are supported. Complete directory snapshots and empty-directory
  removal are supported; no directory FD is claimed. No persistent metadata or durability claim.

The full VFS host harness passes, including fourteen focused policy/slot cases
(actual data I/O, inherited vs independent principal, mode changes, directory
traversal/parent mutation, rename/recreate identity, path/quota bounds,
pre-admission owner binding and last Arc owner retirement, and a private
open description with shared versus independent cursors; and creation,
exclusive-open/truncate/append and native scoped metadata; atomic replacement,
no-replace, unlink, stable handle retention and quota; and lease bound; exact bounded directory snapshot/removal; and chmod of an
unlinked leased inode without altering the recreated name; and positioned
read preserving the actual shared cursor and unlinked inode). Native fixtures
in two independent boot-local roots verify ordinary admission, inherited
child and thread I/O, in-place exec, mode changes and actual denial,
fresh independent workspace, privileged-root refusal, no ambient /tmp alias,
bounded errors, clean process exits and VFS handles. Existing MemFS allocation
behavior still applies; no new kernel OOM or durability guarantees established.

## Private descriptor bridge

Open=7 is explicit; it exposes regular file data through
a real process descriptor, rather than a raw backend handle. The shared
description owns an immutable slot, stable actual MemFS inode handle, and
access mask; the backend cursor is shared on descriptor duplication.
Directory traversal is checked at open. Each read, write or seek checks the
current ordinary actor, exact slot and actual inode identity. Reads and
writes also check the original open mask and live inode mode. Close/dup2/table-full and process cleanup release ownership via existing
descriptor retirement; the slot remains alive until the last owner releases
it. This first target refuses IPC export, spawn inheritance, in-place exec
while open, file-backed mmap, truncate, fsync, metadata and mutable status.
The open transaction reserves an unpublished descriptor while the owner
lock is held before mutating the workspace, preventing FD-table exhaustion
from partially creating/truncating a file. It allocates its open description
before mutation; workspace I/O never takes a process lock in reverse order.
Creation uses explicit effective mode; read/write rights must be granted by
that mode. Exclusive creation refuses before mutation, truncate retains
inode/mode, append recalculates EOF under the workspace lock before every write.
Metadata=8 is a fixed native little-endian v1 record of actual inode, native
lineage, size, mode and type, with checked output copy after unlock.
No automatic POSIX path bridge or mode/UID fabrication is introduced.

Both native QEMU fixtures check normal musl read/write/lseek/dup/close over
an explicitly opened native descriptor with exact data, shared/independent
offsets, post-open mode changes, exclusive-create, append, truncate,
actual metadata and unchanged bytes on denied operations. Host checks confirm the same description
type retains its bounded backend handle, keeps its slot alive, and closes
the actual handle only on last Arc release.

## Gates before native Git can use this

1. Native private slot admission is implemented and qualified as above.
   Before existing VFS/Git use, design explicit actor-bound integration from
   an existing admitted native filesystem authority. Do not mount it as an
   unchecked ambient backend or share a user-selectable UID/path. Review
   workspace lifecycle, capacity, retirement and parent access at that boundary.
2. Route all ordinary native operations reaching managed storage through
   the same actor-aware policy, or fail closed. No ambient/legacy lookup
   fallback. Integrate VFS mount resolution, path/cwd/exec, open/create and
   actual descriptor admission, FileCapability child/create/remove/move,
   SpawnArgs, rename/unlink/rmdir and metadata operations without permitting
   an alternate unchecked path. Preserve legacy root/system/protected
   namespaces untouched. The private descriptor bridge including explicit creation is qualified, but
   inheritance/exec and namespace adapters need additional semantics.
3. Integrate real creation modes in SpawnArgs, actual umask policy,
   qualified regular-file replacement, no-replace and versioned private metadata into the managed namespace.
   Do not change frozen Stat/Fstat layout. No persistent owner/mode claims
   before DunitFS format and migration are designed. No POSIX UID/GID or
   stat placeholder mapping until identity/metadata contract is justified.
4. Requalify actual ordinary-process QEMU A/B admission and data/mode
   effects after VFS integration, covering all alternate API routes, metadata
   publication and teardown; the current private service proof is not that
   evidence. Only then expose managed VFS chmod and corresponding musl
   adapters.
5. Native original Git init/add/commit/log, real lock and atomic replacement,
   exact object and tree output; no skipped upstream ownership or write
   protection checks. Remote HTTPS and PBC remain separate gates.

The private native service is intentionally not an ambient mount. A
partially integrated global chmod or mode field would create a false
security/compatibility promise.

### Qualified private inode leases and atomic publication

The description now owns the actual MemFS open handle. The namespace lock
serializes replacement, publication and unlink; existing source/destination
handles are bound to their actual node IDs so no stale path can retarget them.
Replacement of an existing destination reuses its path allocation and map
entry after validating both parent permissions, source and destination kinds
and map consistency; no allocating operation follows the first mutation.
No-replace publication tests destination absence and renames under the same
workspace lock. Files with no names remain charged for bytes and node count
as long as any open description survives. Closing the final backend handle
retires the orphan inode and metadata. Descriptor metadata identifies the old
inode after replacement/unlink rather than the new name's inode.
Actual native fixtures check source/old destination cursors and exact bytes,
same-name semantics, denied parent and directory target with no changes,
no-replace refusal, publication, unlink, path recreation, retained quota and
release after close. Host fixtures enforce the per-slot lease bound.
Directory traversal was authorized when the lease was opened; a later path
rename or directory search-mode change does not retroactively revoke the
lease, but live inode read/write mode still governs I/O. No ambient alias or
global POSIX permission semantics are introduced.

### Qualified private directory snapshots and descriptor chmod

ListDirectory=13 copies the real direct child inode/type/name records in a
single actor-aware directory snapshot after checking actual directory read
and search permission. At most 128 entries, 80 bytes each, no silent
name truncation, fabricated inode, partial result or ambient fallback.
A too-small capacity refuses before output mutation. The client owns the
immutable snapshot and cursor; mutation is visible only in a new snapshot,
and entries may be stale by the time the client opens them. Native snapshot
enumeration intentionally does not claim directory FD support. Empty-only
RemoveDirectory=14 checks actual parent write/search and the backend's
directory kind/emptiness. The root is fixed. ChangeModeFd=15 checks the
actual current ordinary lineage and leased inode, including after unlink;
live original descriptor I/O observes its new mode and any recreated name
keeps separate metadata. Both operations preserve native authority limits.

ReadFdAt=16 is a bounded positioned read on the exact stable inode lease,
checking the original open mask and current live mode without changing the
backend cursor even on EOF or failure. This permits actual upstream Git
pack window copies using NO_MMAP, not a global memory mapping.

Next Git gate: usable workspace pathname/current-directory adapter and
descriptor/metadata translation preserving real owner policy, with ordinary
Git tests. No
pre-stat-plus-replace emulation of no-replace publication.
