# AArch64: isolated no_std Rust secondary command service

The private, default-off `arm-secondary-rust-service-probe` extends the
actual asynchronous AP IRQ and BBM qualification. Green Tea now runs a
real Rust command/state computation in each AP's own high-half
translation context; the BSP and AP use the same Rust challenge,
validation, response and digest logic. This is not a second kernel,
arbitrary RPC, ordinary application SMP, general task migration or a
shared-memory allocator.

`secondary_compute.rs` contains the pure bounded state transition:
admit only generation 1..3 and exactly completed+1, reject overflow,
replay, skipped generation and an incorrect target-derived payload,
then compute the fixed reply and candidate digest. The AP commits
that candidate only after hardware IRQ acknowledgement and any
required private BBM operation has genuinely succeeded. The private
AAPCS64 call takes five u64 values and a caller-owned 24-byte result
pointer. Rejection writes no result. There is no global mutable state,
kernel pointer in a command, callback, allocator, panic or general
kernel service dependency.

The linker emits the callee in its own 4 KiB-aligned RX section with
a one-page size assertion and aligned separation from other segments.
The prelaunch image validation requires an executable/module physical
page, actual kernel RX/EL0-denied mapping and exact symbol extent.
Each AP independently maps only that page at
`0xffff800000060000`, in addition to its already isolated architectural
entry, stack, vector, data and device mappings. It checks actual
AP-local AT translation/rights before use. The callee itself samples
its executing PC with one PC-relative architectural instruction, and
the BSP requires the returned real high-half PC and exact accepted/
rejected call counts after authoritative CPU_OFF. The AAPCS64 caller
preserves the AP-specific live caller-saved state; architectural entry,
register/vector save/restore, IAR/EOI, controlled translation fault,
barriers and power transitions remain assembly where needed. The
private earlier polling/assembly-compute feature configurations remain
separately testable.

The actual linked Rust callee is 96 bytes/24 instructions: no
relocations, external calls or branches, loads, global addressing,
stack writes, or system-register access. Only bounded stores to
the immutable x5 result pointer occur, and branches/PC witness stay
within the isolated RX section. The following reproducible guard
inspects the linked bytes, not just annotations:

```sh
python3 tools/test_arm_secondary_compute.py
python3 tools/test_arm_secondary_compute_elf.py build/kernel.elf \
    --objdump /path/to/llvm-objdump
```

The ELF guard intentionally fails closed if compiler output requires a
new instruction/addressing pattern. Actual altered-instruction negative
tests rejected a linked call, store through the wrong base, and clobber
of the result pointer. The host test executes actual shared validation
for all three generations, wrong target, corrupted command, replay,
skip, zero, and overflow.

Native QEMU virt PASS covers GICv2/4 CPUs (three APs, nine positive Rust
calls) and GICv3/8 CPUs (seven APs, 21 positive Rust calls). Each callee
reports actual relocated PC 0xffff800000060034. The replay fixture
executes one accepted Rust command and one rejected duplicate per AP
after two real hardware SGIs; broken BBM cancellation accepts one
command, and the withheld-first-SGI fixture accepts/rejects zero.
All prior async IRQ, actual BBM translation fault, timer, strict OFF
and exact PMM balance requirements remain. This is a safe small step
toward ordinary no_std Rust AP kernel execution, not normal SMP.
