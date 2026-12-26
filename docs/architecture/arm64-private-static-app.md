# Native ARM64 VFS static application qualification

The opt-in `arm-el0-probe` kernel can now admit a real static Minimal
application from the mounted immutable VFS archive. This is separate from
the external trap-fixture lane and is not a production Process/PID table,
scheduler, interactive shell, ambient terminal, or ABI advertisement.
The explicitly tagged private Limine selector contains two paths; no
application name or expected output is compiled into the kernel. Missing
selector performs no admission. The release image builder never installs
the private selector or enables this feature.

The selected image is read by the existing bounded `vfs::read_exec_image`
snapshot operation; the shared ELF decoder validates machine, static
load policy, W^X, entry and program headers. Actual detached ARM user
page tables are built and the common initial stack supplies canonical
argv[0], argc, argv/envp and auxv, with the explicit early static no-libc
randomness policy (no fabricated AT_RANDOM). The same scoped task
registry as the two-root and Sleep qualifications owns the actual frame, user address space, descriptor table, directory,
arena and optional checked immutable Fsck grant. Prepare and Ready precede
hardware entry; the registry derives the selected frame/root and retains
the exact Returned admission across SVC validation. The owner is exclusive
on the bootstrap CPU; existing watchdog and 128-trap bound stop a
non-completing workload. The registry publishes its one-shot terminal
result only after actual resource destruction.

The common native Mmap request validates the exact existing x86 syscall
argument rules before file/anonymous handling. x86 still delegates to
its Process mapper including lazy/guard/fixed policies; no change to
numeric values, fd/offset compatibility or authority. The private ARM
job admits only libdunit's automatic-address anonymous RW allocator
request, via real owned inactive-root mapping transactions in an 8 MiB
arena disjoint from all ELF LOAD segments. Every map is backed by actual
PMM frames, zeroed by the existing mapper, NX, not replaced. It cannot
map files, shared memory, stack, guard, MMIO or requested fixed addresses.
Unsupported legal forms are rejected, not faked. The private arena is
retired with its root. General ARM mmap/munmap/mprotect and Process VM
scheduling remain separate.

Slot 0 is an authenticated read-only VFS open description recorded in
the shared OwnerRefs ledger. Slots 1 and 2 are genuine write-only
handles in a new exclusively owned unmounted MemFS, not the global
namespace or a serial-output stub. Separate read-only handles allow
actual byte-for-byte capture after guest exit. The shared Read/Write
requests and real checked user-copy mechanisms run on the detached root
while the trusted boot table is active; descriptor numbers outside
these three slots do not grant any access. Capture writes are bounded
to 16 KiB per stream. The existing GetPid call returns only the actual
selected Returned owner's nonzero identity, checked to fit the existing SDK's u32 result.
It grants no Process lookup, kill, wait or global statistics. Unavailable
syscall IDs return ENOSYS; no ABI query is synthesized. The fixture checks actual guard, cursor, capture
size, stream closure, root physical-frame baseline, VFS open-description
and backing-handle baseline before retiring the lifecycle fence. Output
is hex-encoded only after actual capture reads; the host checks the
exact transcript independently.

The host `tools/fixtures/arm64_static_app/make_job.py` builds the normal
Minimal archive from the four architecture-validated package binaries
and explicit test stdin, plus the private selector and exact expected
stdout/empty stderr markers. It chooses the unchanged ordinary calc
program, not a special kernel-aware executable. Multiple arithmetic
expressions, error handling and exit exercise real libdunit buffering,
format allocation and its native 64 KiB heap grow. The normal calc
source/binary interface is not changed. The host mmap equivalence
fixture compares every small flag/protection combination at valid and
invalid addresses to the original production check.

Native proof runs the existing SVC/fault/watchdog/stack/reentry fixtures,
then the selected package image, in the same disposable image via
`tools/arm64_el0_probe_image.py --static-app <selector> --archive <root>`.
Use the marker file produced by make_job and the normal QEMU harness.
A nonfeature kernel with the same selector and root must never run the
private workload. Only the selected package's controlled single-owner
execution is qualified; the other real Minimal ELFs remain validated
images until their required services and actual process ownership are
ported.

The task's working directory is now an owned canonical value shared with the
actual x86 Process field, clone/inheritance, SpawnArgs Chdir action and native
GetCwd/Chdir. GetCwd emits path plus NUL through one checked owner-bound copy
and returns path byte count (excluding NUL). An invalid final page causes no
partial path write. Chdir parses a bounded owned path, validates the normalized
candidate against a real directory, and commits only on success.

The original opt-in selector V1 starts in the actual namespace root and does
not admit Chdir. A V2 private selector additionally carries one trusted,
canonical non-root startup directory and explicitly grants **directory
metadata checks only** within that subtree. Normalize before checking the
component boundary; attempted escapes return EACCES without outside lookup.
This is not a chroot or a new general filesystem policy: V2 admits no
ambient Open, arbitrary Stat, process lookup or other rights. The existing actual stdin and private
stdout/stderr descriptions remain the only stream grants. Dropping the owner
retires the working directory alongside the other resources. Ordinary x86
processes retain their existing namespace semantics.

The external `tools/fixtures/native_cwd_scope` application checks exact
GetCwd count, trailing NUL, untouched output tail, zero/short/invalid buffers,
a page-straddling bad terminator, relative/absolute paths, invalid UTF-8/NUL,
missing/file-as-directory errors, and scoped boundary rejection. The same
source on ordinary x86 exercises a real relative file open, inherited cwd,
child-only SpawnArgs Chdir, rollback of an invalid child directory, and unchanged
parent state. Neither path fabricates
a PID or system-wide process statistics.
For ordinary x86 qualification, pass `--x86-base <terminal root archive>`
to the same fixture generator; it validates the native ELF, refuses path
collisions and emits the command markers without a private ARM selector.
The x86 harness must check the actual command serial span for any user fault
and the two child waits with normal exit status.

An optional explicit private peer selector can admit a second bounded
static job into the same empty, retired registry, after the first actual
result was consumed. It cannot inherit a shared Fsck grant. The
`arm64_pid_scope` external SDK executable is admitted twice with the
same verified image/input and independently observes its own changed
nonzero identity, actual stdin, cwd, anonymous heap and captured stdout.
A host evidence checker compares both guest byte transcripts with the
exact registry identities and verifies distinct retirement; neither the
expected app path nor a PID constant is compiled into the kernel.
This is not a general process spawn, PID namespace, or scheduler.

The actual returned registered owner can now use native ClockGetTime via
the same checked common service as ordinary x86 dispatch. Its numeric
output span and full mapped write permissions are checked in that exact
owner's address space; neither a raw PID nor an address in another root
grants access. Monotonic time is the real CNTVCT-backed source. Unqualified
UTC is EOPNOTSUPP; invalid selectors are EINVAL and invalid spans/mappings
are EFAULT before any partial output. This does not admit Sleep/WaitSet,
global Process or SystemStats.

The external ordinary SDK `arm64_registered_clock` fixture exercises
`dunit::time::Instant::now/elapsed` and `realtime_secs` as well as native
aligned/unaligned ClockGetTime and complete cross-page fault tests. It
runs twice through actual registered owners, with real stream, cwd and
heap ownership. The host checks both captured timestamps and IDs against
the actual distinct registry retirements; time must not regress between
the owners. Existing standalone ClockGetTime qualification is unchanged.

V3 private selection appends one canonical regular read-file path under the
explicit V2 startup directory. It does not grant reading the directory tree,
existing stdin path, app images, or any other namespace entries. Trusted
admission creates a real VFS anchor on the selected backend incarnation;
subsequent matching names reopen independent read-only descriptions on that
pinned backend, verify the same actual object under the backend lock, and
publish only local owner slots. No ambient namespace lookup or global FD
number is supplied to the guest. Exact normalized path matching precedes
lookup; unrelated existing and missing names both fail EACCES. Write/create
flags and unsupported descriptor modifiers are explicitly rejected. The
private owner is bounded to four extra local descriptor slots starting at
slot 3. It admits the existing native Open/Stat/Fstat/Seek/Read/Close forms
only for the granted regular data file, using the common wire/user-copy
services. The original redirected standard streams retain their separate
authority and cannot be closed through this grant. Explicit close releases
the slot reference and invalidates its binding; root retirement drops all
remaining references and the actual grant anchor. This is not a public
FileCap or a global Process namespace. The separate parent/child wait proof
rejects V3 selectors; it neither grants nor inherits these file rights.

The ordinary external SDK fixture `arm64_scoped_file` exercises the existing
`File::open/metadata/read/seek/close` and low-level exact metadata wire,
independent cursors, relative naming after actual Chdir, capacity refusal,
direction/path/flag validation, malformed pointers and cross-page EFAULT
with no partial user output (the existing Read cursor rule remains intact).
It explicitly closes and reuses a local slot, leaves one actual granted
description for registry retirement, reads its actual per-owner stdin and
captures exact file bytes with the real owner ID; two separately admitted
owners are checked from real captured serial. Host tests use the shared
actual MemFS backend to verify independent handles, directory/device
rejection and fail-closed replacement of an anchored incarnation.

V3 also admits the established native `Dup` syscall within its four extra
local slots only. A negative signed second argument selects the lowest
available slot; a nonnegative argument selects that exact slot (dup2).
Both the source and explicit destination must belong to slots 3..6; the
source must own a live granted read description. The original standard
streams, high-bit numeric aliases and out-of-scope descriptors cannot be
duplicated or replaced. A full subrange returns ENFILE, an invalid source
or explicit destination returns EBADF, and a valid self-dup is an exact
no-op, without allocating a new generation.

The actual x86 Process and V3 owner share the destination planner;
retention and retirement of their actual backend capabilities remain the
respective owners' responsibility. A V3 dup clones the existing OpenFile
Arc, sharing its real cursor rather than reopening the file. Replacement
retains the source before retiring a displaced binding and publishes a
fresh identity. Closing one alias does not close the underlying description
while another still owns it. Registry retirement checks every live
binding, invalidates the table, releases the anchor and confirms actual
root backend handle counts have returned to baseline. Grant accounting
distinguishes actual backend opens, new alias bindings, replaced bindings,
explicit slot closes and remaining retired slots. The existing `arm64_scoped_file`
fixture and its exact original retirement markers stay unchanged.

The independent external SDK fixture `arm64_scoped_dup` checks lowest-free
and exact dup2, identical-source no-ops (including a full table), shared
cursor across aliases, independent reopen cursors, replacement of both an
independent description and an existing alias, capacity/authority refusal,
close and fresh generation reuse, final shared-description retirement, and
actual per-owner stdin/stdout with two independently registered owners.
No transfer, stdio redirection, general process descriptor namespace or
new ABI is claimed.

V3 admits existing native Fcntl commands 0–5 on the actual granted
regular-file slots only. Descriptor CLOEXEC state is per binding; both
Dup and Fcntl minimum duplication use the same actual shared description
and byte cursor. Fcntl minimum duplication requests a vacant slot at or
above the minimum within the grant, never replaces an existing slot.
The two alias forms respectively clear or set CLOEXEC. A valid ABI
minimum below slot 3 is clamped to 3; if none is free at or above the
minimum in 3..6, ENFILE is returned. A minimum outside the native fd
range is EINVAL. Same-slot Dup preserves that slot's CLOEXEC; dup2 into
another slot clears it. Independent Open creates new status state.

The shared architecture-neutral command decoder preserves the existing
x86 argument/errno and access-mode calculation; actual backend effects and
cleanup remain with the owner. The private read-only regular description
can report APPEND and NONBLOCK status bits jointly across aliases without
granting write access. Its reads are synchronous actual MemFS reads, and
its writes remain denied; no writable ARM VFS or blocking pipe service is
claimed. Original V3 Open's unsupported modifiers remain explicit errors;
the new explicit Fcntl acts only on an already-owned description. CLOEXEC
is real per-binding state, but no private exec transition is added.
Fcntl command 6 (pipe creation) and unknown commands return EOPNOTSUPP;
no ambient namespace, stdio control/duplication, transfer, or new ABI
is admitted. V1/V2 and child-wait do not gain this service.

External SDK fixture `arm64_scoped_fcntl` exercises both actual V3 ARM
owners and ordinary x86 Process dispatch: validated command and flag
errors, per-binding CLOEXEC, shared status/cursor across aliases, minimum
duplication, real reopen independence, failed write and safe cleanup. The
ordinary x86 test exposed a pre-existing permission-ordering defect: a
read-only description with APPEND enabled could seek to EOF before its
backend denied a write. The OpenFile now retains its immutable actual
open-time write access and rejects that write before any append seek,
with the same PermissionDenied result. Writable append and backend
mutation checks remain unchanged.
