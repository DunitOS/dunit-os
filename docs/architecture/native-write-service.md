# Shared native Write service

The common bounded WriteRequest in `kernel/src/native_write.rs` owns the
complete kernel-buffer copy returned by the existing authenticated user-memory
copy routine. The 64 KiB copy limit is shared with Read; incomplete input
is rejected before any backend write. No temporary user pointer, mapping
guard, process identity or ambient descriptor authority is held by the
request. The owner callback supplies the genuine write operation; its actual
short count and VFS errno are returned, never invented.

The existing x86 `sys_write` retains FD-number and zero-count handling,
the existing Process FD lookup, network/packet/wait/display branches,
and PTY/stdio/pipe routing. It uses the same checked user-copy function,
with the same page-pin and permission semantics. Its VFS branch passes
the vetted request to the original `pin_file(vfs_fd)` and
`OpenFile::write` operation, retaining actual backend locking, append
cursor, and page-cache invalidation. Unsupported/unauthorized FD targets
still use their old policy; no new native ID, errno or rights were added.

Existing host VFS/DunitFS tests include actual short/failed ownership
and input checks, real read-only denial, and real append write after
seeking the open description backwards. Existing pinned user-memory
copy tests remain independent.

## Private ARM qualification, not writable root

ARM's mounted VFS remains deliberately read-only. The opt-in external
Write fixture instead receives two **real backend handle identifiers**
in an exclusively owned, fresh, unmounted MemFS instance. One handle
was opened WRITE-only, the other READ-only on its private file. The
test dispatch accepts only those exact two handles; neither identifies
a global VFS entry or a production Process FD. The WriteRequest input
is copied with the existing checked UserAddressSpace readback
from the actual inactive owned root. Only the private owner's actual
MemFS::write may consume the copied bytes. No fake terminal/stdout
service, OpenFile analogue, alternate user process, or root permission
bypass is introduced.

The native ELF checks three successful real writes (18 bytes), EBADF
on an ungranted handle, EACCES from the actual read-only backend
handle, EINVAL for oversized input, EFAULT for null and a source crossing
an unmapped page, and zero count. Kernel readback through the genuine
read-only handle verifies that the file's actual data equals all
successfully committed guest bytes in order, both actual file cursors
are correct, no rejected write changed the file, and both private handles
close. The mounted namespace descriptor count and root MemFS file,
directory, byte and handle counts remain unchanged. The earlier ELF,
SVC, clock, Read, watchdog and exact PMM reclaim probes remain mandatory.

Build the real external libdunit ELF:

    CARGO_TARGET_DIR=build/write-fixture-target cargo rustc --locked --release \
      --manifest-path tools/fixtures/arm64_write_service/Cargo.toml \
      --target aarch64-unknown-none-softfloat -Z build-std=core,alloc \
      -Z build-std-features=compiler-builtins-mem -- \
      -C link-arg=-z -C link-arg=max-page-size=0x1000 \
      -C link-arg=-z -C link-arg=noexecstack

Add its optional `--write` module to the existing private ELF probe
image alongside native call, fault, timeout, stack, clock, Read and
the real Read data archive. Use `tools/arm64_write_service_markers.json`
to require Exit(46), actual private handle closure, unchanged mounted
root, and all eight external fixture jobs retired through the shared
runnable observation queue. A normal kernel never executes these supplied private modules.
This is native EL0 QEMU qualification of the common bounded copy/write
contract, not production ARM task admission, a writable ARM VFS, complete
native syscall availability, or physical-hardware support.

## Backend-owned append error semantics

Dynamic APPEND belongs to an actual x86 OpenFile description. Previously
that wrapper moved the shared cursor to EOF before a fallible backend write.
A writable description could therefore change its offset despite an
immutable-data refusal, size-limit error or I/O failure. The write now
selects append position inside the real backend's locked transaction.
MemFS and DunitFS share their ordinary/raw-handle append implementation
with this explicitly requested append path: calculate EOF from the live
node, perform the existing write, and commit its handle offset only on
success. No extra namespace resolution, reopened path, guessed size or
global descriptor is involved. Both dynamic Fcntl status and existing raw
backend APPEND flags still work. DevFS retains its previous stateless
seekability check and real write path; unsupported backends fail explicitly.

This does not claim all persistent disk writes are atomic across a short
physical transfer: DunitFS retains its existing block-level error,
extent and cache-version handling. It guarantees that failed regular-file
append does not publish an unwritten next cursor. Actual MemFS and DunitFS
host tests check immutable/size-limit errors and injected short block
writes; an external native x86 SDK fixture verifies actual EFBIG and
immutable refusal, two shared aliases, independent append descriptions,
status changes, rename/unlink while pinned, actual data and device cleanup.
No normal ARM writable namespace or public ABI change is introduced.

## Synchronous final close errors

Native Close previously discarded every backend close result, including
a real DunitFS final metadata-publication error. An explicitly retired
numeric descriptor is now consumed exactly once, and if its OpenFile is
the synchronous last actual owner, its backend close/flush result is
returned (after dropping the namespace guard). An EIO must not be retried
by calling Close on the old number. DunitFS v3's existing recovery rule
remains: a failed publication freezes further mutation until an explicit
successful fsync completes it. No durable success is inferred from close
if a different global owner or in-flight I/O/mapping pin retains the
description; a later last-pin Drop is still best-effort, and explicit
fsync is the way to obtain a durability result. Existing DunitFS unlink
may already consume an internal handle; retiring the still-valid logical
descriptor therefore remains successful. Dup2 replacement still returns
its committed new binding even if closing the displaced description
fails. Rights, handle inheritance and native ABI numbers are unchanged.

The actual DunitFS host regression uses an injected short header write,
and the external native x86 SDK fixture uses a one-shot QEMU block EIO
on a disposable Data partition. It checks final-alias EIO, consumed
descriptor, mutation blocked after failed v3 publication, explicit fsync
repair, and dup2 replacement success after a displaced close error.

## Ordering a failed payload transfer

An installed v3 Data write may change a prefix of existing data before a
later block transfer fails. Its metadata and file offset need not change.
The filesystem now records a payload-ordering obligation before issuing
actual data writes (including zero extension). A subsequent fsync/final
close with no dirty metadata still runs the registered ordering barrier;
a failed barrier retains the obligation for retry. A complete normal
metadata publication consumes the same obligation through its existing
three barriers, and a clean read-only workload does not issue extra
barriers. A payload-only barrier never advances the metadata generation.
Existing v2 semantics, volume format and native ABI are unchanged.

The host regression exercises actual short block I/O, failed/retried
barriers, explicit last close and duplicate fsync. The installed native
SDK fixture `tools/fixtures/native_payload_barrier` uses a real one-shot
VirtIO EIO at the second existing payload sector and observes actual QMP
flush counts and exact disk bytes. This orders the possible written prefix;
it does not make the failed write atomic or guarantee physical power-loss
recovery.

## Legacy v2 allocation admission

A decodable, CRC-valid legacy v2 slot is not necessarily safe to mount
writable. Its bitmap must reserve the metadata range and every decoded
live extent, and a file must not contain self-overlapping extents. The
existing node scan separately rejects overlaps between distinct files.
Legacy loading now uses the same required-live-allocation validation as
strict installed Data; extra allocated bits remain compatible in legacy
v2, whereas installed Data and v3 still require exact population. If the
newest legacy candidate is unsafe, the loader checks the older candidate
and otherwise uses the existing read-only salvage path. Mount/validation
never repairs or writes the bitmap. Existing historical v2 fsck verdict
semantics and the on-disk format/ABI remain unchanged.

The native fixture `tools/fixtures/native_legacy_alloc` uses the ordinary
archive-root legacy boot and a disposable v2 partition with a synthetic
CRC-valid bitmap omission for one genuine existing file. Before the fix,
a second created file may reuse that live sector; after admission refuses
mutation, the original file remains readable and exact. A valid legacy
control still permits a distinct file write. No transfer or disk-format
policy is widened.
