# Private registered ARM64 call-scoped WaitSet

The existing native WaitSetWait ABI (relative timeout in monotonic ns, 32B
Interest / 24B Event records) now has one explicitly bounded opt-in ARM
static-owner service. It is not the global persistent WaitSet descriptor
implementation; Create/Ctl/Poll, IPC, Process, sockets, PTY and arbitrary
numeric global fd sources remain unsupported by this profile. The shared
request validation, immutable owned interest snapshot, timer/timeout
selection and FIFO event encoding are also used by the normal x86 service;
actual x86 Process authority, producer checkpoint/restart and probes stay
with its original service.

ARM binds descriptor interests only to the actual selected owner's local
descriptor table. It reports READ for its actual pinned regular input and
read-only granted file descriptions (including EOF, where read returns
immediately), WRITE for its actual unmounted capture handle with remaining
capacity, and never grants another operation or consumes a byte/cursor.
Missing bindings fail EBADF; unsupported global IPC/Process interests
fail EOPNOTSUPP. Excessive counts, flags and malformed records are rejected
using the existing ABI. Entire output is page-preflighted, input copied
before decoding, and actual encoded event data copied only through the
same owner address space. A replaced numeric binding cannot retarget an
existing snapshot.

Already-ready intervals or zero timeout deliver ordinary level snapshots;
otherwise the earliest actual absolute timer interest/relative timeout
must fit the 500ms private hardware wait bound and remaining 8s job. A
non-ready wait exceeding the private bound (including infinite) returns
EOPNOTSUPP, or EAGAIN if the bounded interval will not fit the remaining
job. No shortened successful wait, fake IPC/pipe/Process readiness or
unbounded private idle. An already due absolute deadline during setup is
reevaluated without claiming a blocked IRQ wake. Otherwise actual owner
Blocked/Ready shares the exact finite deadline registration used by Sleep,
including monotonic owner wait generations across different syscall types,
real IRQ acknowledgment, and immutable checked copy/result before publishing
Ready. The separate hardware registry retires before the next EL0 watchdog.

The external SDK fixture uses a real V3 read-file grant, redirected streams,
actual local close/reopen, EOF and non-consuming mixed FIFO readiness,
validation/error and unowned-source checks, actual TIMER event and timeout
wakes interleaved with Sleep, and checked user-copy boundary. Two distinct
registered owners verify exact output and its independent retained objects.
No ARM physical timing or general process scheduler claim.
