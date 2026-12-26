# Registered private ARM64 Sleep

The existing native `Sleep` syscall is now admitted within the opt-in
registered standalone static-app profile. It does not expose a normal
ARM process scheduler, a public PID table or an ambient timer capability.
The real selected returned owner is the only wait target. Sleep(0)
returns immediately without timer use. The private finite policy admits
1..500ms (the same limit as the separate native pair proof); larger
arguments return EINVAL and a request that cannot fit the remaining
8s private job has EAGAIN rather than early successful completion.
The normal x86 syscall/ABI is unchanged.

The caller first drops its per-native-entry 250ms watchdog. A temporary
exclusive timer owner reserves the same real common wait registry and
registers the actual task identity and absolute monotonic deadline. The
private returned ticket becomes Blocked; its hardware root/frame remain
owned while the boot CPU waits with a finite actual GIC IRQ witness.
This owner-relative wait generation is monotonic across successive
hardware registry instances, whose local generation sequence may reset;
a stale wait from the same task cannot alias its newer Blocked state.
The sole exact timer completion is consumed after genuine GIC ACK/EOI,
the temporary owner retires and compare is quiesced, and only then
is x0 written and that same frame published Ready. Stale/duplicate owner
wake attempts are rejected. The kernel idle witness is additionally
clipped by the overall job deadline. Errors fail closed, no synthetic
elapsed-time wake or false Exit, and cleanup retires timer before root.

The external SDK fixture executes zero/oversized raw native calls,
three actual 75/120/500ms sleeps (including real libdunit wrapper),
checks guest monotonic elapsed and actual retained private writable RAM,
GetPid identity, and reads/writes through existing owned streams. Two
sequential selected owners verify generation restart cannot cross owner
identity, actual 3/3 wakes, preserved finite watchdog, captured input
and per-owner physical/resource reclamation. Native GICv2 and GICv3
proof uses existing canonical QEMU harness; no physical SoC timing claim.

A separate external boundary fixture repeatedly admits real Sleep intervals
until its guest clock exceeds 7.575s, then checks that a further full
500ms request cannot fit the remaining job budget and returns EAGAIN
without an extra blocked/IRQ event. It reports actual elapsed, rejection
call duration, exact completed count and identity before successful Exit.
Both GICv2/GICv3 actual QEMU lanes verify no shortened successful sleep.
