# AArch64: bounded generation-tagged coherent AP mailbox

Private default-off `arm-secondary-mailbox-probe` extends the existing
simultaneous AP qualification, not the public task or IPI ABI. Every
participating AP has its own already-validated high-half translations,
stack, physical context, and matching Normal-WBWA inner-shareable BSP
handshake alias. No AP enters the shared heap, process table, scheduler
or general kernel exception dispatch.

The mailbox contains distinct ready, command, and reply fields on
separate cache lines. The BSP writes the per-AP, per-generation
challenge and Release-publishes the monotonically increasing generation;
the AP uses LDAR before reading it. The BSP sends an actual directed
SGI1 to every AP without waiting for any reply. Each AP must receive the
hardware SGI1 token (including GICv2 sender validation) and EOI it,
admit exactly the next generation, validate the cookie-derived challenge,
compute a deterministic reply depending on the command, and Release-
publish the ACK. The BSP acquires/checks every target's ACK and replies
before publishing the next generation. There is no live HHDM alias
access or cache-invalidation shortcut. Three bounded generations (1, 2,
3) execute, with independent per-AP architectural counter deadlines.
The final isolated AP context must agree on exact generations, actual
SGI count and digest of every command/reply. Only after a final hardware
timer witness and strict PSCI OFF may it be reclaimed.

A negative two-AP replay executes one real generation, then repeats
the actual hardware SGI1 without changing the generation or command.
Each AP EOIs both SGIs, rejects the stale generation, leaves completed
generation and original reply unchanged, performs no timer operation,
and powers OFF. The BSP checks actual returned per-AP context
including two hardware IRQs and one result, then confirms exact PMM
balance. The earlier real withheld-SGI deadline cancellation and
unpublished multi-job OOM probes remain active. Unknown power status
retains the entire group and fails closed.

Native QEMU virt qualification: GICv2 4CPU (3 current APs, 9 positive
mailbox deliveries), GICv3 8CPU (7 current APs, 21 positive deliveries),
each with 4 extra actual stale-generation negative-test deliveries and
the real prior two-AP no-SGI timeout. These are isolated bounded
coherent command/reply barriers, not general RPC, ordinary SMP
scheduling, live shared page-table modification, device-driver IRQ
dispatch, or physical phone support.
