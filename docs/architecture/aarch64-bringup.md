# Green Tea: AArch64 EL1 bring-up

There is one source tree and one `kernel` Cargo package. Its crate entry
selects a native implementation at compile time. x86-64 still builds the
existing full Green Tea kernel. AArch64 currently reaches early memory, native archive validation and
architected timer interrupts, but has no scheduled EL0 processes.
This is not a second OS, an ARM installer, a completed port or an emulation
of x86 applications.

## Boot and memory

Limine v8 on AArch64 UEFI passes control to Rust at EL1. The early path verifies
the IRQ mask before touching the translation regime, validates the firmware
memory map, and reserves bitmap storage and the live DTB pages. The bitmap
allocator and its SpinLock transactions are the same `pmm_pool.rs` implementation
used by the full x86-64 kernel. Cache reclaim and publication remain runtime
policy outside that shared allocator. The bootstrap owns the pool exclusively.

An ARM EL1 TTBR0 root and all descendant tables are allocated from that pool,
zeroed and written through verified direct-map translations. TTBR1 remains
firmware-provided. The limited four-level 4 KiB walker creates EL1-only,
non-executable normal WB RAM or validated Device-nGnRnE peripheral mappings.
It rejects invalid/noncanonical/null/unaligned VAs and duplicates, publishes
new table chains only after all missing levels have backing, and never
replaces a live descriptor. Unmapping breaks the leaf, invalidates the VA
for all ASIDs, then releases data; empty descendant tables are removed and
a full EL1 TLB invalidate precedes recycling them. Full-system barriers are
deliberate for this initial BSP owner, including Limine's outer-shareable
table-walk regime. No SMP mapping lock, ASID assignment or EL0 admission exists.

The native smoke uses multiple table branches, writes/reads real memory via
new low virtual mappings and verifies the HHDM alias. Hardware `AT` probes
prove EL1 read-only write denial, EL0 denial, and removed translations.
It remaps the same VA to a different physical frame, checks the old frame
is untouched, rejects device unmap and duplicate mappings, and checks PMM
accounting returns to baseline after data and empty table release. A root and firmware-described PL011 and GIC MMIO mappings remain live until
park.

Do not assume the firmware DTB is always tagged bootloader-reclaimable:
QEMU virt/AAVMF returned an original DTB inside a USABLE range. Before
parsing, the kernel checks its span and verifies each virtual page translates
to the expected physical page; before PMM initialization the exact DTB page
range is excluded even when firmware considers it free. An enabled root-bus
PL011 is required. There is no fixed UART physical address. Platforms with
nested address translation, an ACPI-only console or unsupported MAIR/TCR
settings do not qualify. Only the tested QEMU virt model is qualified here.

## Native root archive and interrupt delivery

The shared no-allocation DUNITRD1 decoder is also used by the normal x86 VFS
loader. The ARM bootstrap selects exactly one architecture-specific Limine
module tagged `dunit-root-archive`, verifies its physical allocation and every
translation before decoding the full archive, and ignores the legacy x86
installer payloads. The common ISO carries separate x86 and AArch64 native
archives. Four real ARM Minimal utilities (dsh, dufetch, calc, fsck_dunit)
build against the Dunit SDK and pass architecture-specific ELF checks; they
are not yet executed at EL0. The v0 syscall numbering is unchanged; the
AArch64 wrapper places the native number in x8 and uses `svc #0` with x0–x5
arguments and x0 return.

The bootstrap detects GICv2 or GICv3 and the virtual timer interrupt from the
actual firmware DTB. It maps only checked register pages, establishes a
privileged exception stack and vector table, and enables the selected
controller and timer only after validating their configuration. The native
probe receives three IRQs via the appropriate acknowledge/EOI path, records
counter deltas, and verifies GPR/SIMD register preservation. This is a
single-BSP interrupt witness, not a scheduler, SMP, or EL0 claim.

## Reproduce

Use the repository Rust nightly and rust-src, LLD, QEMU for Arm, AAVMF and
mtools. A Limine v8.x-binary checkout at `limine/` is the same input used
by the x86 image build.

```sh
make arm64-smoke-esp
DUNIT_AAVMF_DIR=/usr/share/AAVMF python3 tools/qemu_test.py \
    --arch aarch64 --disk build/arm64-early.img --uefi --accel tcg \
    --qmp-transport stdio --workdir build/arm64-run \
    --markers-file tools/arm64_boot_markers.json \
    --post-boot-delay 0 --boot-timeout 60 --timeout 90
```

`make kernel-aarch64-early` creates `build/green-tea-aarch64.elf` without
building any medium. `arm64-smoke-esp` adds BOOTAA64.EFI and a deterministic
Limine configuration to a disposable FAT file. An independently assembled
dual-architecture EFI ISO may be passed with `--iso` in place of `--disk`.
Use the same ISO bytes in both guest firmware runs to prove shared media.
The ARM runner's readiness marker is the **early IRQ boundary**, never
the existing x86 terminal readiness marker. Run `make dual-arch-smoke` for the
common image on x86 BIOS/UEFI and AArch64 UEFI GICv2/GICv3; see
[the dual-architecture gate](dual-arch-smoke.md).

## Next milestones

- Qualify per-task exception context and guarded EL0 entry/return; scheduler
  dispatch, SMP and no-lost-wake remain unqualified.
- Own TTBR1/HHDM and establish the full AArch64 per-process address-space
  lifecycle, user permission policy, ASIDs, SMP TLB and context switch.
- Port native ELF loading/ABI dispatch, execute the built AArch64 utilities and qualify init,
  IPC, VFS, devices and desktop in a guest before reporting session support.
- Universal release/installer support additionally requires per-ISA boot and
  app/interpreter payloads, correct installer selection and negative tests.
  Neither public syscall numbers nor on-disk formats are changed here.

Primary specification: [Limine v8 boot protocol](https://github.com/limine-bootloader/limine/blob/v8.x/PROTOCOL.md).

Architectural reference: [Armv8-A memory management](https://developer.arm.com/documentation/101811/0100).

## Shared static ELF image admission

`kernel/src/elf/decoder.rs` owns the explicit little-endian ELF64 header,
program-header traversal, file bounds, checked image rebasing and common
LOAD segment validation. It does not import `alloc`, inspect page tables, or
map/copy a page. The x86 loader's existing `ElfParser` adapter collects the
same verified segment iterator into its existing allocation-owning image
plan; legacy x86 ET_EXEC shared-page behavior and dynamic/interpreter policy
are retained.

For the initial ARM static admission profile, call
`ElfDecoder::parse(image, Architecture::Aarch64)?.bounded_static_plan(user, stack, max_image_bytes)`.
The checked machine id is 183. The validated plan exposes the entry, exact
file-backed portions and memory sizes of LOADs, rounded page spans and flags,
mapped PHDR metadata, reserved stack and one-page guard. The complete plan
must succeed before any mapper consumes segments. Each iteration borrows
the original immutable bytes and uses the same segment decoder; the
caller owns memory allocation, zero-fill/BSS, final permissions, cache/TLB
maintenance and rollback.

This early profile deliberately rejects ET_DYN/interpreters, PT_TLS and
unknown load semantics, a missing or inconsistent mapped PHDR table,
nonzero ABI flags, invalid 4 KiB segment congruence, overlapping rounded
LOAD pages, writable-executable LOADs, an entry outside a complete
file-backed aligned instruction, missing/duplicate/executable GNU_STACK,
and stack/guard overlap or out-of-budget image pages. This narrower ARM
profile does not tighten the old x86 loader. The caller must pass its
approved user VA range; the current test uses
`0x00200000..0x0000800000000000`, a 64 KiB stack ending at
`0x00007ffffffff000`, and the immediately preceding unmapped guard page.
The separate early stack bound is at most 1 MiB. No device mappings are
granted by this API.

Run the shared production decoder's host regressions and concrete native
binary admission check separately:

```sh
rustc --edition=2021 --test tools/test_arm64_elf_plan.rs -o /tmp/arm-elf-plan-tests
/tmp/arm-elf-plan-tests
rustc --edition=2021 tools/test_arm64_elf_plan.rs -o /tmp/arm-elf-plan-check
/tmp/arm-elf-plan-check build/architectures/aarch64/userspace
```

The concrete test requires the actual locally built ARM Minimal binaries,
not synthetic ELF headers. A successful static image plan and an ARM
no-allocator decoder build establish admission, not task execution, privilege
transition, syscall return, dynamic linking or full application support.
