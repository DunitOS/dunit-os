# Native ELF program-header table host preflight

The build gate `tools/check_userspace_elf.py` previously accepted the exact
native dynamic probe that the real x86-64 kernel rejected at ELF launch.
The failed executable's `e_phoff=64`, `e_phnum=8`, `e_phentsize=56` describe
448 bytes; its `PT_PHDR.p_filesz=p_memsz=504` still includes a missing
56-byte program header. Exact failed ELF SHA-256:
`d227504e32aa903f24c8f812dc3c0a52c43ae5e8adff00e1501682291c9eb139`.
The earlier strict native QEMU harness exited 1, missing the dynamic
success/exit marker (`exec: ELF launch failed`). ISO SHA-256
`2219c7fcd0e0247c958409f94ccf12855b79af24381ce1f48d425be2608a6336`,
raw serial SHA-256 `d2a39f1c27b969c9de25279f01a0c516f0fe50d8c93337fe8083f3f721d788aa`.

Match the existing unchanged `ElfDecoder::program_header_bytes` and
`aux_program_headers` predicates: table offset 8-byte aligned, at most
256 program headers; at most one explicit `PT_PHDR`, exactly `e_phoff`,
`e_phnum * e_phentsize` file bytes and equal memory bytes; declared address
must be the uniquely derived file-backed `PT_LOAD` mapping of that table.
Contradictory mapped addresses fail even if `PT_PHDR` is absent. The actual
interpreted-main loader also requires a mapped table. An undeclared static
image with no mapped table retains the kernel's existing stack-copy AT_PHDR
fallback. No kernel/ABI or linker contract is changed. The host gate is
not a replacement for the complete runtime loader.

## Independent regression

```sh
python3 tools/test_elf_phdr_host.py -v
# Optional real native fixture controls; these inputs are existing exact ELFs,
# not compiled or executed by the test. Header mutations are in memory only.
rustc --edition=2021 tools/test_elf_phdr_kernel_oracle.rs -o "$ORACLE"
python3 tools/test_elf_phdr_host.py -v --kernel-oracle "$ORACLE" \
  --native-elf "$GUARD_PIE" --native-elf "$GUARD_STATIC" \
  --native-elf "$CORRECTED_DYNAMIC" --native-rejected "$OLD_BAD_DYNAMIC"
```

The host oracle includes the actual kernel `decoder.rs` unchanged; it
checks the auxiliary table and main image plan without mapping or running an
ELF. Three genuine accepted inputs and one genuine rejected input were used:

| Retained native ELF | SHA-256 | New host gate and exact decoder oracle |
|---|---|---|
| QEMU-qualified C++ guard PIE | `beb1cb240e6e28a34bd5fe1507b472d7a21e5220a2a30ce654327c959c0ef674` | PASS |
| QEMU-qualified C++ guard static ET_EXEC | `39f8bff5f0f5a89d460be57e8868890a32eca131e21bdd4a6ac3984b300ae4b4` | PASS |
| Corrected actual dynamic probe, rebuilt qualified linker layout | `1d9d97601349b45e53d8a801c465fbf8493d0df85e4d782d6cee9eda02a99a95` | PASS |
| Earlier actual guest-refused dynamic probe | `d227504e32aa903f24c8f812dc3c0a52c43ae5e8adff00e1501682291c9eb139` | FAIL (exact PT_PHDR table mismatch) |

Both validators reject five independent in-memory header mutations of
**each** of the three genuine positives: stale +56 and short file-table
size, wrong table file offset, unequal memory size, wrong mapped address.
Structural tests additionally cover duplicate/ambiguous declarations,
partial/unmapped table, static fallback, interpreted main, and common
program-header offset/count bounds. Actual eight host regression tests pass
with the real ELF inputs and the exact kernel source oracle. Existing M6
host tests passed 10 (one Meson Python dependency unavailable and skipped),
release dynamic ELF host tests passed 11. No new binary is checked in.

The corrected dynamic executable has 10 headers / 560 bytes, exactly
matching `PT_PHDR`. Its separately rebuilt DSO SHA-256
`594955f3c8e5660310c897773512d33c51a79cd4ff38d2fdb7c877d4f15e776b`
uses the genuine native target. Actual corrected local QEMU gate (separate
from this host test) passed all three no-grant vector witnesses, all exits
0 and clean VFS, unchanged exact marker manifest. Corrected ISO SHA-256
`d62f9be729836ceeb5fa6322e2e5ce2b1738e099fddf3a0390336ca1423ca0`,
serial SHA-256 `a3abfdd00b6da3adb10b275775fa0818741c6ee3e29e39b6ab1fe236e52771ef`.
No working browser or production privileged dynamic role is inferred.

## Static selected role launch gate

Use the existing genuine native linker profile, not a binary-header patch.
For each final selected role, run `check_userspace_elf.py` **without**
`--allow-dynamic` and the real host kernel-decoder oracle. Confirm the
private PID1 `static_role` gate as well: ET_EXEC, x86-64, nonzero entry,
64-byte header, 56-byte program headers, count 1–128 and table inside file,
no `PT_INTERP` or `PT_DYNAMIC`. Review `readelf -lW` for valid file-backed
executable entry, file/memory bounds and no writable+executable LOAD;
qualify a nonexec stack and actual static TLS separately (unique PT_TLS,
filesz<=memsz, nonzero memsz<=1 MiB, file extent valid, power-of-two
alignment <=4096). The host oracle also uses the actual high stack guard
and checked x86 image range; it does not allocate guest pages or prove TLS
or runtime. Do not retain stale objects or alter PHDR bytes post-link.

Measure the final actual file size and page-rounded LOAD union for each ELF
before boot. Archive-backed `/system/libexec` files borrow the pinned Limine
module bytes; the 16 MiB MemFS cap applies to owned-file writes, not these
sealed boot payloads. Ordinary selected `SpawnArgs` copies each whole file
into a kernel Vec via `read_vfs_file`; kernel heap grows with contiguous
PMM regions, and geometric Vec growth may transiently need old and new
capacity, while freed heap regions are reusable but not necessarily returned
to the PMM. Actual LOADs eagerly allocate private process pages, plus stack,
TLS, page tables and runtime data. Budget for pinned whole initrd, ordinary
writable archive copies, sum of all mapped LOADs, transient+retained kernel
heap and runtime headroom; check measured artifact sizes and sufficient
host RAM/disk before choosing QEMU memory. The separate in-place Execve
8 MiB file limit is not the selected SpawnArgs path. Actual three-role
memory/launch and full engine/runtime remain unqualified by this host proof.
