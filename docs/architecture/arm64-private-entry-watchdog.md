# Private registered ARM64 app watchdog

The registered static-app qualification uses a new real 250ms watchdog
for each native EL0 entry, not a whole-session timer left running during
image preparation, checked copies, VFS, mappings or UART output. The
private HAL entry callback arms it after validated root/frame, the
reserved execution ticket and EL0 timer/mask access are secured, directly
before actual hardware entry. Existing other private watchdog users have
their established timer semantics unchanged.

The actual hardware compare is bounded by the earlier of the new entry's
250ms monotonic deadline and the overall 8s job deadline. IRQs stay masked
on the kernel continuation. Every actual SVC return drops the watchdog
before kernel service work, stopping the timer and clearing a pending
level interrupt before a subsequent entry. A real lower-EL IRQ must
acknowledge the expected GIC interrupt and observe the actual monotonic
deadline, never infer a timeout from a user-controlled return code or
kernel-side elapsed guess. The retained finite 128-trap budget and
overall monotonic deadline also stop repeated valid calls.

On any failed selected static application, the outer private owner
destroys its actual registry/session and checks PMM reclamation net of
page-aligned kernel heap growth and the actual VFS description/root handle
baseline. No successful Exit result is published for an aborted job.
The existing scoped child wait, file-grant authority, CWD and static
workload selection remain unchanged. This is not a public process
scheduler/kill API or an ARM physical timing qualification.

Three external native SDK ELF jobs test the mechanism via actual VFS
selection: a legitimate workload with over 400ms cumulative guest
monotonic time, bounded volatile user work separated by many real
ClockGetTime calls, real heap/input/output; a genuinely nonreturning EL0
loop with an actual GIC IRQ at the unchanged 250ms entry deadline; and a
stream of real valid GetPid calls exhausting exactly the 128-entry trap
bound. Negative jobs must reclaim the actual owner without a successful
exit. The independent host log checker verifies capture/interval and
negative/cleanup evidence; no fixture executable or expected app name is
compiled into the kernel.
