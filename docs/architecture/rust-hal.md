# Rust HAL migration: first native x86 slice

Green Tea keeps one common kernel. Platform entry, local CPU state, local
interrupt mask operations, controller setup, MMU and context switching are
architecture mechanisms; the scheduler, VM policy, VFS, IPC, process and handle
management stay common. Existing x86_64 Dunit userspace ABI, disk formats and
GUI protocols are unchanged. ARM64 user ABI/context, GIC, MMU, timers, platform
devices and boot integration need independent qualification.

This tranche removes four old C translation units: ports, platform HAL,
CPU-local records and the unused test counters. Rust implements the same six
x86 port I/O symbols, PIC remap/mask order and BSP initialization, early COM1
driver and GS / kernel-GS-base CPU-local setup. The first tranche left GDT/IDT routines intact; the second tranche below
replaces those C/ASM translation units. NASM context, syscall and hardware
entry code remain transitional and unchanged. No duplicate implementations. The unused long-mode VGA int10
helper and unreachable constant-true test counters are removed, not silently
reimplemented. The early C boot adapter calls the Rust UART exports; normal
Rust serial records use the same byte writer with the existing lock.

`tools/gen_cpu_local.py` generates C, NASM offsets and Rust aligned CPU-local
records from the same x86-specific schema. Every Rust field offset, structure
size and alignment is compile-time checked against that generator. The global
record remains zeroed, aligned 64 bytes; BSP publishes each AP bootstrap stack
before startup; GS base/index and initialized publication preserve the original
ordering. This is native x86 state, not an ARM structure.

CPU-local mask/IRQ query, mask/unmask, relax, and terminal halt live under
`kernel/src/arch` with actual x86_64 and AArch64 instruction implementations.
The lock guard retains its acquiring CPU's prior IRQ mask. x86 idle uses the
original STI;HLT interrupt shadow; AArch64 DAIF.I masks only IRQ (not FIQ,
SError or debug). Its halt uses DSB/WFI. No x86-specific port I/O or fake
interrupt controller is exposed on ARM. ARM scheduler idle is deliberately
not connected until GIC/interrupt delivery and no-lost-wake prove it,
instead of treating WFI as equivalent to STI;HLT.

The following migration tranches migrate the bootloader facts/early entry
adapter (now completed below), then remaining PIC/APIC and timer setup
preserving the current entry frame ABI;
Rust-owned minimal x86 exception/syscall/context assembly using `global_asm!`
or naked entry only where hardware requires it. On ARM, actual boot/MMU,
exception vectors, GIC and timer, process context/user entry must integrate
common kernel subsystems, not an independent OS fork. Qualify boot, SMP,
memory/VM, process/user mode/syscalls and scheduler before claiming a
complete ARM kernel. Tiny architecture-specific machine instructions in
Rust are required; the goal is no independent C/NASM HAL implementation,
not the removal of machine instructions.

References: [Arm GICv3/v4](https://developer.arm.com/documentation/102412/latest)
and [Linux arm64 idle configuration](https://docs.kernel.org/admin-guide/kernel-parameters.html).

## Descriptor-table Rust migration (second tranche)
The x86 GDT/TSS and IDT table construction now use Rust byte encoders in
`kernel/src/arch/x86_64/descriptors.rs` and privileged setup in
`descriptor_runtime.rs`. Compile-time checks preserve the previous C layout:
10-byte table pointer, 104-byte TSS with RSP0 at offset 4 and IST1/IST2 at
36/44, aligned per-CPU GDT storage of 49,328 bytes, three 16 KiB interrupt
stacks, and 16-byte IDT entries. The existing kernel/user segment descriptors,
selector values, ring-0 interrupt gate type and #DF/NMI IST assignments are
unchanged. GDT far return and IDT load are machine instructions owned inside
the Rust module. The separate GDT/IDT C and trivial ASM translation units are
removed; existing ISR, context and syscall entry assembly is still
transitional. The layout tests alone are not sufficient: the exact x86 target was compiled
and linked, then the native minimal image booted via the official QEMU
harness in BIOS (one vCPU) and UEFI (two vCPUs). Both passed GDT/IDT/PMM,
terminal/dufetch user ELF execution and, on UEFI, the two-CPU readiness,
IPI and timer handshake. These proofs use emulation, not physical hardware.

`rustc --edition 2021 --test tools/test_x86_descriptor_layout.rs` checks
the actual byte encoders independently of privileged host operations.

## BSP/AP entry and bootloader handoff (third tranche)

The x86 Limine requests and boot-time response handling now live in
`kernel/src/arch/x86_64/limine.rs` and `boot.rs`. Request IDs, base revision 3,
revision-0 payloads, x2APIC request flag, memory-map bound, GPT UUID byte order,
clock/ACPI values and remaining private MP C linkage are preserved. The
null-aware raw records retain the old loader response checks and reject an
absent or null first framebuffer before reporting it available, while pure
`boot_options.rs` owns the bounded exact argument parser, installed-mode
priority, forced terminal path and archive/module selection. No heap is used.
The x86 raw records are transitional until the remaining C MP transport is
ported; ARM's already-qualified Limine binding and entry remain unchanged.

The BSP and AP stack/CR3/FPU instruction boundaries now share one tiny
`global_asm!` unit (`machine_entry.rs`). The x86 Rust target enables SSE2, so
BSP FPU setup moves from the start of `kernel_main` to the machine entry,
before Rust instructions. AP's established setup is unchanged. Both disable
FSGSBASE, preserve stack size/alignment and enter Rust/C with a clear direction
flag. All other policy, including user/syscall selectors, stays unchanged.
Four translation units are removed, leaving MP/APIC C and ISR, syscall and
context-switch NASM as the remaining x86 migration targets. Neither firmware
protocol nor Dunit public ABI changes. The host fixtures run the real option
parser and Limine byte contracts; exact BIOS/UEFI boot and AP handshake must
also be tested for this tranche. Both native BIOS UP and UEFI SMP2 passed
all required GDT/IDT/PMM, boot payload, shell and user ELF handoff markers
under QEMU (including both CPUs' readiness, IPI and timer handshake).


## AP bring-up and APIC transport (fourth tranche)

The last compiled native HAL C unit (`hal/src/mp.c`) is replaced by
`mp.rs`, `mp_state.rs`, `apic.rs` and `registers.rs`. The private `hal_mp_*`
entry points remain available to the existing common kernel. MMIO xAPIC and
MSR x2APIC register sequences, local flags guard, calibrated AP timers,
BSP watchdog behavior, serial IPI clock brackets, EOI and spurious handling
retain their prior values and ordering. The per-CPU state and one-shot boot
rendezvous are typed atomics, preserving acquire/release and relaxed fields.
BSP validates the complete bounded Limine AP topology before any AP launch.
Invalid duplicate/null/missing BSP entries cannot leave a partial startup or
index permanent stack storage out of bounds. AP's untrusted early stack entry
is a small Rust-owned `global_asm!` sequence: validate slot, switch stack/CR3,
normalize existing FPU/GS policy, then call Rust. No compiler-generated code
runs on the AP before this handoff. The private Limine CPU layout and the
64-byte slot strides remain compile-time checked.

Boot-only diagnostic workers are feature-gated instead of weak C symbols;
production behavior is unchanged (unsupported boot probe returns failure).
The ordinary scheduler and NMI/IPI ownership, public ABI and privilege policy
are unchanged. The kernel now compiles no C HAL translation units; only
ISR, context-switch and syscall entry/return NASM remain to migrate. Limine's
host installer utility and userspace/toolchain C are separate and unaffected.


## IRQ and context entry (fifth tranche)

The standalone `interrupts.asm` and `context_switch.asm` translation units
are replaced by target-gated Rust `global_asm!` in `interrupt_entry.rs` and
`context_entry.rs`. The actual Rust `InterruptFrame`, `CpuContext` fields
and generated GS record offsets are compile-time checked; the old byte
layout, vector/error-code choices and all externally visible symbols are
preserved. The exception path still clears live DF without changing saved
flags, handles SWAPGS/NMI transition windows and preserves both the durable
user SIMD image and interrupted-context SIMD state. Normal IRQ return uses
IRETQ; the two escape results still branch directly to the existing syscall
fault/context escape symbol. ISR and context bodies are byte-identical to
the previous NASM objects (2,822 and 164 bytes); relocation tests additionally
check the same handler/escape locations, symbol names and -4 addends. Each
of the 256 stubs is independently decoded for exact error-field and jump
semantics by `tools/test_x86_entry_equivalence.py`. No new user ABI or
privilege behavior. The cooperative context symbol is retained; the current
process scheduler uses the existing syscall/context-return entry path.
Only the larger syscall entry/return NASM unit remains in native HAL linking.


## Syscall entry and all-Rust native HAL (sixth tranche)

The final `syscall.asm` translation unit is replaced by target-gated Rust
`global_asm!` in `kernel/src/arch/x86_64/syscall_entry.rs`. Both production
and boot-smoke probe variants preserve every exported symbol and byte of the
previous native instruction bodies (1,456 and 1,743 bytes), including all
GS CPU-local scratch, user FPU save/restore, private stack choice, IF/DF
SFMASK, generation-aware return boundary, IRET selectors, syscall restart,
CPL3 fault/escape, and the private IRQ sample macro. The eight-byte magic
rodata and every relocation symbol/offset/-4 addend are unchanged; external
branch relocations bind directly in the final static kernel. Compile-time
Rust offsets are derived from the previously shared generated CPU-local
layout and real `CpuContext`. `tools/test_x86_syscall_equivalence.py` compiles
both actual variants and pins the exact old code/rodata/symbol/relocation
contracts. No public ABI or privilege-policy changes.

The native x86 linker now consumes only the Rust static archive. ARM64's
existing Rust entry and boot payload remain separate target builds of the
same kernel crate; no C or NASM is linked in either native kernel. The dead
16-bit test boot sector, former C Limine header and generated C/NASM CPU
local offsets are removed; the schema generates Rust layout and constants
only. The NASM tool is still used by a **separate** test-only disk-root probe,
not the native kernel; host Limine tooling and userspace C are also separate.
This completes the Rust language migration of the native HAL, not full ARM64
hardware/userspace support or removal of necessary machine instructions.
