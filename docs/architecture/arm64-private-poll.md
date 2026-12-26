# Private registered ARM64 native Poll

The existing native Poll syscall accepts up to 1024 exact little-endian
8-byte `{fd:i32, requested:u16, returned:u16}` records and an absolute
monotonic ns deadline (0 snapshot, MAX infinite). The shared full-array
validator and result evaluator also replaces the old inline loops in normal
x86 native Poll. Its Process readiness, producer checkpoint/restart and actual
sleep/wake path remain unchanged; negative rows return zero, missing local
fd INVALID, returned count is ready rows, not readiness bits. Every requested
mask is validated (even on negative rows) before probing any object. Only
the returned bytes change; fd/requested are preserved. No new ABI or rights.

The opt-in ARM static owner copies and page-preflights the entire array,
validates all rows and binds each nonnegative descriptor to its exact
local slot generation. Missing/stale bindings report per-row INVALID,
never retarget a replacement by numeric slot or query a global table.
The same actual local regular-file/redirected-stream readiness helper as
call-scoped WaitSet is used. It consumes no file data/cursor and grants no
unsupported direction. No pipe/PTY/socket/process readiness is fabricated.
Immediate ready/zero/past-deadline requests copy exact updated records back.
For a non-ready wait, only an original finite absolute deadline within
500ms and the remaining private 8s job is admitted; otherwise EOPNOTSUPP
(unbounded/out of private bound) or EAGAIN (insufficient remaining job).
No shortened successful timeout. Real private Blocked/Ready and one actual
GIC ACK/EOI use the same persistent owner wait generation as Sleep and
WaitSet; checked result/array copy precedes publication of Ready. An
already due setup race is reevaluated without pretending an IRQ wake.

The same external native ARM ELF observes ENOSYS on the prior kernel and
explicitly captures that return; the old private profile correctly refuses
qualification. After implementation two real independent selected V3 owners
verify exact local mixed/ignored/invalid rows, EOF, close/reopen, maximum
1024 rows, malformed and cross-page copy faults, past/infinite/far deadline
policy and real Poll/WaitSet/Sleep/Poll generation progression. The existing
x86 actual-source host syscall scope test retains every prior max-count,
producer gap, restart/copy-fault assertion; actual x86 raw native SDK pipe
fixture covers the existing Poll wire, read/write, HUP/INVALID, timeout,
real producer wake and validation against a real 4-CPU kernel. No claim of
physical timing or new scheduler.
