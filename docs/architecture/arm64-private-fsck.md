# Native private ARM64 read-only fsck qualification

The unchanged Minimal `fsck_dunit` ELF can now use a real read-only
DunitFS partition snapshot in the existing explicitly selected static
application qualification. The external private Limine volume module
provides the sole immutable partition authority; no native disk device is
registered, no mounted System/Data namespace is changed, and no block
transport is claimed on ARM. Release media never enables the private
feature or ships this selector/volume. The kernel knows no application name.

The existing mounted x86 DunitFS owner and the private ARM read-only
owner include the same wire model (`dunitfs_format.rs`) and recovery
checker (`dunitfs_recovery.rs`). The original superblock validation,
candidate generation order, slot CRC, node CRC/path/range decoding,
duplicate/overlap checks, bitmap diagnostics and verdict selection move
rather than being reimplemented. The x86 mounted metadata wrappers keep
their existing checked block transport, partition validation, mount and
publication APIs. The private snapshot reader admits exact in-bounds
relative sectors from immutable module bytes. The encoding/format
mutation helpers remain x86-only. No on-disk format changes.

The common native Fsck request validates the real complete writable mapping
before scanning. x86 preserves its original installed/recovery partition
selection and errno mapping. Both use the existing 56-byte native report
wire, explicitly initializing its two padding regions. The checker
result is delivered using the caller's checked copy; a failed report
delivery is not success. ARM only admits this service when the trusted
private selector also supplied the immutable validated volume. Other
native IDs/rights are unaffected; production ARM disk/Process support
remains absent.

The existing private static app owner continues to hold the actual
address space and redirected VFS/MemFS streams, and the execution lease
through the real SVC and exit. It checks that the diagnostic's guest exit
code matches its one actual delivered verdict, including legitimate
nonzero degraded/unrecoverable status. Normal non-diagnostic app
qualification still requires its original actual stdin/Exit(0) behavior.

The host `tools/fixtures/arm64_fsck_app/make_job.py` creates a disposable
regular image with the actual installer formatter (v2 or v3), explicit
files, and either a clean volume or genuine corrupted metadata. Degraded
fixtures alter a real record CRC and regenerate the containing slot/header
checksums; unrecoverable fixtures damage both superblock signatures.
The host constructs expected CLI output independently. Actual native
captured bytes, report fields, expected exit, root/handle reclamation and
unchanged volume SHA are checked, not a fake report. A positive fsck
verdict checks metadata consistency, not every data block or a live drive.

Run the existing private image builder with `--static-app <selector>`
and `--fsck-volume <volume.bin>` alongside the ordinary archive and
external SVC/fault/timeout/stack fixtures. The generated job markers are
specific to the exact volume and expected diagnostic outcome. Default
kernel must ignore all private selectors and volumes. No ambient writable
ARM filesystem or physical block controller is implemented by this stage.

The other unchanged Minimal application dufetch remains inadmissible
without a real Process identity and complete native SystemStats/GetCwd
providers. Its SDK PID wrapper converts a negative syscall return to
u32; fabricating a PID or global process/scheduler counts would produce
a misleading report. That is a genuine future dependency, not an
unsupported success stub added here.

## System information contract

The existing fixed `GetSystemStats` record contains 29 u64 words, including
the global process census, IPC queue/capacity counters, network discovery,
physical and heap memory, published root filesystem and uptime. It has no
per-provider availability flag (only uptime). The shared resource
observation now obtains PMM total/free in one pool snapshot, real shared
allocator counters, the actual published root MemFS and the compatibility
monotonic clock. x86 combines these with its actual Process/IPC/NIC providers
and serializes exactly the existing 232-byte ABI.

ARM does **not** substitute a private task census for global process counts,
or invent zero values for unported providers. A complete report is
unavailable and the native syscall returns ENOSYS without writing to the
user buffer. The explicit optional `--system-facts` private qualification
checks actual PMM frame allocation/reclaim, heap owned bytes and root
open-handle deltas, and moving hardware-derived uptime. Its external
SDK-linked ELF checks the incomplete SystemStats refusal and unchanged
sentinel, independently successful monotonic ClockGetTime and its errors.
It is not a general Process or system information service.

The ordinary unchanged dufetch application still requires complete
SystemStats and a genuine task identity; it must not be reported working on
ARM until both are actually provided. Its optional display query does not
grant display ownership. The native x86 fixture additionally checks the full
SDK wire, real root read/open/close counter changes and a complete
cross-page EFAULT. The existing x86 application remains valid regression
evidence; no syscall numbers, rights, report format or app code changed.
