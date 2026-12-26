# Native ARM64 VFS static application qualification

The opt-in `arm-el0-probe` kernel can now admit a real static Minimal
application from the mounted immutable VFS archive. This is separate from
the external trap-fixture lane and is not a production Process, PID,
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
randomness policy (no fabricated AT_RANDOM). The shared execution owner
holds the returned admission across actual SVC validation, checked copies
and mapping operations until successful terminal cleanup or failure.
The real owner is exclusive on the bootstrap CPU; the existing watchdog
and a 128-trap bound stop a non-completing workload.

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
to 16 KiB per stream. Other syscall IDs return ENOSYS; no PID or ABI
query is synthesized. The fixture checks actual guard, cursor, capture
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
