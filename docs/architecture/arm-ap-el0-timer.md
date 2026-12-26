# AArch64: bounded private AP lower-EL0 timer IRQ and watchdog

The default-off `arm-secondary-el0-timer-probe` builds on the actual
private AP EL0 entry/ownership proof. It does not enable a general AP
process runner, userspace scheduling, arbitrary syscall dispatch,
shared heap, cross-core task migration or production SMP.

The existing owned immutable user RX page contains the earlier 48-byte
fixture and, at fixed non-overlapping offset 0x100, an independently
checked immutable 20-byte timer fixture. Initial bytes are prepared
before publication through the real shared UserAddressSpace and PMM;
no executable page is modified while remote. The same private user
TTBR0, guarded RW/NX stack and distinct physical ownership remain.
A separate, aligned high-only EL1 R-X timer entry/vector page is
borrowed into the private AP TTBR1. On GICv2 a separate high EL1-only
Device/NX alias maps just that AP's actual CPU-interface page. On GICv3
the actual ICC system-register interface is used. The user root still
has no low device mappings; actual AT verifies expected physical code
and stack, denied user write/EL1 alias access, and absence of low GIC.

After the earlier private EL0 positive/fault/reject proof, the AP
independently enters two controlled real EL0t trials. The entry saves
its persistent EL1 registers, high stack and VBAR, switches to the actual
retained user root with local TLBI/barriers, installs its timer vector,
and explicitly enables only IRQ in EL0 (`SPSR_EL1=0x340`). `CNTVFRQ`
provides the real architectural counter frequency and `CNTV_CVAL_EL0`
programs a 20 ms one-shot watchdog before ERET. The user receives no
kernel pointers. GPR x0 starts at zero; x1 through x30 each carry a unique
canary; `SP_EL0` points to the exact owned bounded stack.

In the first trial the immutable five-instruction fixture loops loading
one private stack flag. A real lower AArch64 IRQ vector saves all 31 GPRs
on the AP's own EL1 stack, validates the actual origin, SPSR/ELR, user SP,
all distinct canaries and exact selected TTBR0. It acknowledges the true
local PPI 27 via IAR, observes actual `CNTV_CTL_EL0` ISTATUS and
`CNTVCT_EL0 >= deadline`, stops the timer and EOIs the exact token.
Only after those checks does it set the private flag through the
EL1-owned high stack alias; it then restores all 31 GPRs and ERETs at
the unmodified user ELR/SP. The user observes the flag through its own
RW/NX page and produces the terminal private `SVC #2`, actual
`ESR_EL1=0x56000002`. That second lower trap verifies x0=1 (the actual
user flag load), x1..x30 unchanged and the same user SP and exact ELR.
No public syscall is dispatched. The AP restores its own kernel TTBR0,
VBAR and EL1h SP before returning to any code that uses low devices.

The second distinct entry starts an immutable controlled self-loop at
`0x200110` with the same distinct GPRs/SP and actual 20 ms watchdog.
The real lower IRQ validates and acknowledges the same architectural
hardware conditions, then retires the context **without resuming EL0**.
A separate timeout record and return failure are checked against the
restored exact AP kernel root. The earlier physical flag/stack state is
not changed. Both trials clean their actual owned stack alias to PoC.
The existing subsequent real local GIC timer proof and strict PSCI OFF
must still pass. BSP verifies the physical flag, cookie and BRK sentinel
only after authoritative OFF and retires all private roots; exact global
PMM balance is mandatory. The earlier missing-peer abort has prebuilt
roots but no timer selection or IRQ and an untouched physical flag.
If firmware fails to confirm OFF, existing owner retention fails closed;
there is no unbounded general scheduler or promise of hardware portability.

Native QEMU virt final results: 3 APs on GICv2/4 CPUs and 7 APs on
GICv3/8 CPUs, each two genuine lower IRQs with `SPSR=0x340`, normal
`ELR=0x200100`, timeout `ELR=0x200110`, actual PPI `token=0x1b`,
arrival at/after programmed deadline, normal SVC/resume and timeout
no-resume, exact root restoration and physical memory reclaim. The linked
`tools/test_arm_secondary_el0_timer_elf.py` verifies the exact reviewed
4096-byte AX/R-X timer vector page and exact immutable 20-byte fixture,
ELR symbols, no relocations/calls/nonlocal branches. It independently
keeps the previous exact 4096-byte AP EL0 executable guard, and both
previous child PMM and AP EL0 source are unchanged in their public scope.
