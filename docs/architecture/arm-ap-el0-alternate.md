# AArch64: fixed private two-user-root AP context alternation

`arm-secondary-el0-alt-probe` is default-off and extends the actual
private AP EL0 timer qualification. This is intentionally a bounded
**two-context witness**, not a general process scheduler, AP task queue,
public syscall service, cross-core task migration or normal ARM
application execution.

Each AP owns two real, separately prepared `UserAddressSpace` roots,
using the existing shared checked user mapper and real PMM. A/B share
numeric user virtual addresses but have distinct actual root, RX code
and guarded RW/NX stack physical frames. All six physical identities
are checked distinct across every live AP owner before CPU_ON. The
immutable 24-byte fixture is copied at non-overlapping offset 0x180 of
each independently owned RX page, alongside the prior private EL0
and timer fixtures. There is no executable or page-table mutation after
publication. Both owned user trees and both stack pages are retained
until authoritative PSCI OFF, never recycled while an AP may use them.

The private AP TTBR1 contains two additional immutable high RX pages
(entry and aligned vectors), an EL1-only high RW/NX alias to each
owned user stack, and the previous high GICv2 Device alias (or GICv3
architectural system-register interface). Before every user selection,
the kernel checks the actual private AP kernel TTBR0, switches through
it with local TLBI/barriers to exactly the selected retained user root,
and checks AT translation to the exact code/stack frames, RX write
denial, absent guard, denied EL0 high context/stack/GIC alias, and
absence of low device VA. No low device operations occur on a user root.

The real hardware sequence is A → B → A → B, with explicitly bounded
state, not an arbitrary task picker:

1. A enters actual EL0t with its own distinct x1..x30 canaries (0x100+i),
   x0=0, and exact private user SP. An actual user instruction writes
   its sentinel to its own stack. Actual `SVC #4` readiness verifies the
   write, all GPRs, SP, origin and exact ELR before arming the real 20 ms
   virtual counter compare. This private SVC is not public ABI.
2. A's real lower EL0 IRQ (PPI27 / token0x1b) has `SPSR=0x340`, exact
   loop ELR, all 31 GPR/SP canaries, actual ISTATUS and
   `CNTVCT_EL0>=deadline`. The AP stops and EOIs the exact acknowledged
   token, stores all 31 actual interrupted registers plus architectural
   SP/ELR/SPSR into the high retained A frame, and sets A's physical
   stack flag. It restores its private AP kernel root before entering B.
3. B independently writes a distinct sentinel (0x201 instead of
   0x101), performs actual readiness SVC, and is likewise interrupted
   by the real local timer. Its own saved frame is retained and both
   roots are live; the AP restores its kernel root and switches to A.
4. A is resumed using the **actual previously retained** frame bytes,
   not a synthetic reinitialization. It independently reads its own
   flag as 1, produces actual terminal `SVC #3` (`ESR=0x56000003`),
   and the trap verifies x0=1, all other GPRs unchanged, exact saved
   user SP, own sentinel and terminal ELR. The AP restores the kernel
   root, repeats exact saved-frame ERET for B, and validates its actual
   terminal SVC and distinct physical stack. The additional resume
   watchdog is armed against a broken resume; no general scheduling or
   fault recovery is implied. Every normal stage is finite and checked.

Both saved contexts, both task frame arrays, both selected-root counts
(two per task), both exact kernel-root restore counts (two per task),
real timer deadlines/arrivals, physical flags and distinct sentinels,
actual terminal SVCs and final restored AP kernel root are checked.
The existing subsequent normal local GIC timer and PSCI OFF proof must
still pass. Only after authoritative OFF does the BSP invalidate its
old stack aliases and read both actual physical flags/sentinels and
prior cookie/BRK contents; exact global PMM balance is mandatory.
No unknown power transition causes a root to be freed.

Separate real negative cases check actual preparation OOM after retaining
one complete unpublished user owner: second-root prefix rolls back,
both owners and arena reclaim, no CPU_ON. The already-real missing-peer
child deadline proof now prebuilds four actual roots across two APs:
no alt root is selected; all physical flags and canaries remain
untouched, both APs OFF and exact PMM reclaim.

Native QEMU virt GICv2/4 CPUs and GICv3/8 CPUs proofs use actual APs
with the state machine above; no physical-device claim. The linked
`tools/test_arm_secondary_el0_alt_elf.py` verifies exact reviewed 8192
bytes in dedicated AX/R-X entry-vector pages, immutable 24-byte fixture
and exact ELR symbol offsets, no linked relocations/calls/nonlocal
branches, and independently verifies previous EL0 and timer guard
hashes. The actual prior child PMM leaf executable guard also passes.
