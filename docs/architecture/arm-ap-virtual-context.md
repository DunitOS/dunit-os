# Green Tea ARM64 private AP virtual context and directed IPI

The existing opt-in physical PSCI power-on/park proof remains available.
The companion feature `arm-secondary-mmu-probe` (depends on
`arm-secondary-probe`, both default off) adds a bounded **real** AP-owned
virtual context and one directed inter-processor interrupt. It neither
admits multiple live normal kernel CPUs nor changes public syscalls,
capabilities, ABI, wire/disk formats or generic SMP scheduling policy.

## Private root and memory ownership

The BSP allocates, from the common PMM, three reserved physical pages: AP
context, isolated stack, and a single dedicated handshake page. The AP's
physical entry text is a position-independent linked Rust `global_asm!`
section within the same Green Tea kernel; actual AT verifies its complete
physical span as privileged RX backed by Limine executable/module memory.
Two independent temporary table roots are built using the existing native
ARM MMU walker and PMM, not the BSP's TTBR1 or a parallel allocator. Their
borrowed kernel leaves are restricted to privileged RX, RW/NX or Device/NX:

* TTBR0 identity maps the exact physical entry, context/stack/handshake RAM
  and validated GIC MMIO pages (only the addressed controller pages).
* TTBR1 maps the same RX code backing and separate high-half data aliases
  (`0xffff800000000000` code, `0xffff800000010000` context,
  `0xffff800000020000..0xffff800000021000` stack, a lower absent guard, and
  `0xffff800000030000` handshake). The 48-bit/4 KiB walker uses the low
  48-bit walk keys for the sign-extended TTBR1 virtual addresses. No EL0
  access or RWX leaf is admitted by this closed mapping enum.

Both root owners record each exact borrowed leaf and own only their real
page-table frames. Failed construction unwinds all unpublished leaves and
intermediate/root frames; borrowed RAM/MMIO is never freed by those roots.
BSP cleans every table frame to PoC before supplying the physical roots to
PSCI. An actual bounded eight-frame child PMM exhausts after publishing a
private construction prefix; the proof checks exact rollback of both roots,
no release of borrowed code/data, and no remote publication.

The AP begins in the already qualified PSCI physical EL1h state. It writes
actual independent TTBR0/TTBR1, MAIR and TCR (48-bit/4 KiB roots, same valid
physical size and normal/device memory attributes as the BSP; no BSP TTBR1),
uses local `TLBI VMALLE1`, barriers and local I-cache invalidation, enables
SCTLR M/C/I, and transitions by PC-relative branch to the mapped high RX
alias. It sets actual high VBAR, stack and TPIDR, verifies stack push/pop,
reads back TTBR0/TTBR1, TCR/MAIR and SCTLR. Native AT checks code exact PA and
EL1 write denial, high context/stack/handshake exact writable physical PA,
EL0 denial and the absent high stack guard. No ordinary BSP Rust code,
allocator, scheduler, task or global IRQ dispatcher executes on the AP.

## Real cross-core directed IPI and local timer

Only the handshake page is accessed by both PEs while the AP is live. Before
submission the BSP discards its initial HHDM alias and creates a dedicated
privileged RW/NX normal WBWA inner-shareable active TTBR0 alias with the
**same** memory attributes as the AP high/identity handshake mappings. AT
checks that alias's exact PA and EL0 denial. AP is the sole writer after
submission. The two aligned atomic words are published mask first, then
cookie/ready with `STLR`; BSP uses `Acquire` on the matching coherent alias.
No live DC IVAC races the AP's publish; all other stack/context/table data
remain private until PSCI reports OFF. The AP receives exactly one directed
SGI1 after it has configured the local interface:

* GICv2 reads each target PE's actual banked ITARGETSR CPU-interface mask,
  verifies it is one-hot and different from the BSP's banked mask, then
  sends SGIR SGI1 to that exact target list. The AP verifies real IAR SGI1
  token and the sender CPU-interface ID, and EOIs the exact token.
* GICv3 uses the already verified firmware/GICR_TYPER redistributor affinity,
  validates bounded target Aff0, and writes actual `ICC_SGI1R_EL1` with the
  target's Aff3/Aff2/Aff1/Aff0, directed rather than broadcast. AP verifies
  actual ICC_IAR1 SGI1 and EOIs the exact token.

Both paths subsequently execute the prior native local 20 ms virtual timer
PPI ACK/EOI qualification, with interrupt masks retained and no shared IRQ
handler or scheduler. Polling native acknowledge registers is a hardware IPI
and timer witness, not a claim of general AP interrupt dispatch. The AP
shuts down local delivery and GICv3 redistributor, cleans and invalidates
its high aliases, returns to physical identity code/context/stack, cleans
its physical aliases, disables M/C/I and performs local TLBI/barriers before
real PSCI CPU_OFF. The BSP requires the observed ON/ON_PENDING→OFF transition
and retains all frames/roots/active handshake alias if that is uncertain.
After confirmed OFF it retires the BSP handshake alias, releases both exact
private table roots, invalidates the previously clean HHDM context/stack
aliases, reads the actual witness, and reclaims the three owned frames.
Each PE's PMM balance and the complete sequence are exact. Sequential
first-fit root-address reuse is evidence of reclamation, not simultaneous
live AP address-space sharing.

## Verification

Build the real kernel package with `aarch64-unknown-none` and
`--features arm-secondary-mmu-probe`, link the normal kernel ELF, and use
standard `tools/arm64_boot_image.py` and `tools/qemu_test.py` with
`--arch aarch64 --uefi --qemu-arg=-smp --qemu-arg=4` and
`tools/arm64_secondary_mmu_markers.json`. The marker suite requires actual
AP-root child-PMM OOM rollback, all three real virtual-context/SGI1 and
secondary local timer/power-off witnesses, and prior BSP boot proofs.
Independent GICv3 eight-CPU proof requires seven actual affinity witnesses.
The physical-only feature still has its original marker suite and never
requests virtual contexts or SGI handshake; the ordinary kernel remains
BSP-only. Native x86 ABI and scheduler implementation are unchanged.

The AP virtual qualification is deliberately sequential and peers retire
before memory reuse. It proves private high-half translation admission and
an actual directed cross-core IPI, **not** concurrent normal kernel entry,
SMP scheduling/allocator, multi-CPU address-space/TLB shootdown, or physical
phone support. Those require subsequent ownership and concurrent runtime
qualification. See Arm PSCI DEN0022E §6.4 and Arm Architecture Reference
Manual A-profile (translation regime, barriers, cache maintenance and GIC
system register interfaces); GICv2/GICv3 behavior here is qualified on the
named QEMU virt hardware and firmware only.
