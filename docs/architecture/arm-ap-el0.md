# AArch64: bounded independent AP EL0 qualification

`arm-secondary-el0-probe` is default-off and extends the actual prior
AP-specific translation, local IRQ, mailbox, BBM, Rust service, atomic,
and common child-PMM private qualifications. It is not a general
process scheduler, native application runner, public syscall service,
shared heap, physical-phone support, or production SMP.

The BSP prepares a real `UserAddressSpace` with the existing checked
mapping/ownership path and common PMM. Its immutable 48-byte fixture is
copied to an owned EL0 RX page, a separate owned RW/NX page supplies the
bounded user stack, and the preceding guard is absent. Each AP has its
own user TTBR0 root, code and stack physical frames, in addition to its
existing independent AP kernel TTBR0/TTBR1, high privileged context and
stack. Physical identities are checked distinct before CPU_ON. The
private user tree is never mutated while remote; its table walk and two
owned data pages are cleaned to PoC before submission. The BSP does not
read any remote data through its old cached alias before strict PSCI OFF.
One immutable AP entry/exception vector page is mapped high R-X, never
EL0-accessible; the actual user stack additionally has a high EL1-only
RW/NX alias solely for bounded PoC maintenance.

After the existing directed SGI/mailbox generations, each AP saves its
persistent EL1 register set, installs its own aligned VBAR and switches
locally to its retained user TTBR0 with `DSB`, `TLBI VMALLE1`, `ISB`, and
instruction synchronization. Actual AT probes verify exact RX physical
backing, denied EL0 RX write, exact writable stack backing, guard
translation failure, inaccessible low GIC and high kernel context,
and EL0-denied privileged stack alias. No BSP or low device code may
run while this root is selected. User registers are initialized without
EL1 pointers; ERET genuinely enters EL0t. No untrusted/arbitrary program
is admitted and every user instruction path is straight-line/bounded.
The private entry masks all asynchronous exceptions; it does not pretend
that AP user interrupt scheduling has been implemented. An uncertain PE
is retained by the existing strict power-transition protocol, not freed.

The first actual lower EL0 SVC (`ESR_EL1=0x56000000`, `ELR=0x20000c`)
validates the private immediate, x8 marker, actual user SP and per-AP
cookie written to the stack. Its response is not a DunitOS syscall.
The private user fixture verifies the modified result after actual ERET,
then produces the following deliberate fault chain, validating the exact
ELR/FAR, lower-EL syndrome and translation/permission type each time:

| Actual trap | ESR_EL1 | FAR_EL1 |
|---|---|---|
| Absent user guard read | `0x92000007` | `0x7ffffffee000` |
| User RX page write attempt | `0x9200004f` | `0x200000` |
| User RW/NX instruction fetch | `0x8200000f` | `0x7ffffffefff8` |

The target of the NX test is an actual BRK instruction on the stack, so
an unexpectedly executable data page would terminate qualification rather
than execute arbitrary data. No generic page-fault bypass or dynamic
syscall dispatch exists. The high vector restores the original AP kernel
TTBR0, its VBAR and its saved EL1h SP before low MMIO or caller code.
A second distinct actual ERET enters the same retained user root at a
separate immutable `SVC #1` instruction. This unexpected immediate
(`ESR_EL1=0x56000001`, `ELR=0x20002c`) is rejected: no EL0 resume, no
accepted response, separate exact restored-root record. The previously
accepted SVC/fault and restoration witnesses remain intact. Only once
the second rejection has returned to the original AP kernel root does
the actual existing local GIC timer proof and power-off cleanup execute.

The BSP separately proves real shared user-mapper OOM after allocation
of an unpublished RX prefix, with exact rollback. A missing-peer
child-PMM deadline trial has two actually prebuilt private user roots;
its cancelled APs never select either root, and strict OFF permits the
BSP to verify untouched physical stacks and exact global reclamation.
For successful groups the BSP verifies each distinct returned physical
cookie and unchanged BRK sentinel only after strict OFF, before dropping
all low/high kernel roots and user owners. Real PMM balance must match
the pre-preparation baseline. No uncertain source or live PE is freed.

The linked guard `tools/test_arm_secondary_el0_elf.py` verifies an exact
reviewed 4096-byte AX/R-X page, exact non-executable 48-byte fixture,
actual checked ELR symbol offsets, no relocations/calls/nonlocal branches,
and correct executable permissions in the linked load segments. It is
not a general arbitrary-code sandbox. The existing actual common child
PMM Rust leaf executable guard remains unchanged.
