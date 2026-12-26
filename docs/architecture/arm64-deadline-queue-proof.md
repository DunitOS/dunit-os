# ARM boot deadline queue witness and delayed scheduling

The BSP qualification of the common wait registry and actual GIC timer
still requires exactly two acknowledged hardware IRQ deliveries and three
consumed completion records. Equal-deadline token 1/2 records must complete
in FIFO order; cancelled and stale generations cannot wake and a stale
notification checkpoint cannot admit a wait. No simulated clock/event or
scheduler is involved.

The original proof anchored all deadlines to one short boot-time window.
If the host descheduled QEMU while IRQs were masked, the first valid
replacement might already be due by the time the expired earliest compare
was inspected. Or two intended distinct IRQ batches could legitimately
coalesce. Such a proof failure did not demonstrate broken hardware but
previously aborted bootstrap without identifying the failed stage.

The new proof first registers a far live sentinel, programs its actual
hardware compare, registers the equal/live pair and a closer generation
for the same token. It observes that closer compare actually expired with
IRQs masked, no count/completion, then cancels its exact generation and
clears the stale level source before programming the earliest live pair.
An observed lost pre-delivery phase window can retry at most twice, with
increasing still finite margin. Retry requires zero actual IRQs or ready
records, exact cancellation of every owned pending generation and verified
registry/timer retirement. A registry invariant, unexpected interrupt,
early wake or failure after servicing a real IRQ cannot be retried away.

After the first real IRQ, the two equal records are consumed FIFO; the
actual hardware compare has rearmed to the far sentinel. Retire that exact
generation and register the same third token at a fresh near deadline.
This avoids waiting seconds for the separation guard and lets the second
real IRQ prove exact consumption of its new generation. The second raw
IRQ witness has its own one-second hardware-failure bound. A host pause
that still coalesces the far guard is a named failure, never counted as a
second IRQ. The original boot readiness marker is retained; new serial
failure-stage diagnostics and real crossed/deadline/observed values allow
independent reproducible qualification. Normal scheduler/syscall policy
and ARM/x86 public ABI are unchanged.

`tools/check_arm_wait_proof.py` independently checks the actual serial
sequence: masked cancellation observed not earlier than its own deadline
and strictly before the live pair; first completion observed not before its
deadline; fresh tail deadline strictly after first observation, second
completion not early. It also checks contiguous, at-most-two zero-IRQ
retry records and rejects a successful marker on an expected failure. A
separate qualification source overlay can deliberately hold the actually
expired masked compare until the first live deadline passes, using the
real counter without changing any timer/queue/IRQ state. That overlay is
not part of the production source patch or normal boot behavior.
