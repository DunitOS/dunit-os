# AArch64: bounded actual secondary IRQ-vector qualification

The default-off `arm-secondary-async-irq-probe` builds on the private
AP-owned translation, mailbox and break-before-make fixtures. It does
not admit a normal AP scheduler, task migration, general interrupt
service, or a shared heap. Each AP still owns its independent high
stack, TPIDR, private vector table and local GIC CPU interface or
redistributor. The previous polled-IAR path remains available only
when this additional feature is disabled.

The private asynchronous waiter establishes one explicit expected
phase (directed SGI1 or final virtual-timer PPI), register canaries,
the real counter deadline and a hard iteration bound. It actually
clears DAIF.I, then waits on its own context result without polling IAR.
A real current-EL, SPx IRQ enters the dedicated vector entry, which:

* saves the complete x0–x30 GPR frame on the owned 256-byte high stack
  allocation, verifies actual SPSR pre-exception EL1h with IRQs unmasked,
  exact frame SP and high TPIDR;
* acknowledges the actual GICv2/GICv3 IAR token and validates the expected
  interrupt ID, plus GICv2 SGI sender. For timer delivery it verifies
  ISTATUS while enabled and disables the virtual timer before EOI;
* performs exactly one valid-token EOI, records the actual delivery
  and status, sets I in saved PSTATE (one delivery admission), restores
  the complete integer frame and returns through ERET. Spurious IDs
  are never EOI'd; unexpected tokens/phase or vector state fail closed.

The resumed waiter checks selected caller-saved register canaries,
SP, TPIDR and actual IRQ-masked return state. Successful delivery count
and register-witness count must agree exactly with three mailbox SGIs
and one timer per positive AP. The fixture uses no floating-point/SIMD
registers or user context; this is not general task-switch preservation.
Withheld-first-SGI deadline checks zero asynchronous vectors; replay
checks two vectors and one completed mailbox generation; abort after
breaking the leaf checks one vector and actual timeout before any make.
All earlier actual BBM, fault, timer and strict PSCI OFF/PMM ownership
proofs remain required.

Native QEMU virt PASS covers GICv2/4 CPUs (three APs, 12 positive
asynchronous IRQ vectors), and GICv3/8 CPUs (seven APs, 28 positive
vectors). No AP ever enters the BSP's exception vectors or task
registry. This proves bounded actual per-AP asynchronous IRQ and
integer frame operation on those virtual machines, not physical phone
support or production SMP scheduling.
