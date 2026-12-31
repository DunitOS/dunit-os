# Native runtime file-path closure witness (2026-12-31, developer only)

**Actual guest verdict:** live `/system/lib` contains ordinary mutable files;
legacy installed Minimal's actual activated System is read-only. In both tests
an explicitly ordinary Dunit native process performed the VFS checks. No actual
loader, DSO, application binary, catalog or production file was modified. Only
`wing-mutability-fixture.bin`, a 15-byte disposable dummy, was written in the
live case. No NetRoot, NetConnect or other capability grant was added. This
is not an engine load, an installed browser deployment, or a new ABI contract.

## Why this witness matters

The existing live archive MemFS seals `/system/boot-services` and
`/system/libexec`, but not `/system/lib` (`kernel/src/fs/memfs.rs`,
`kernel/src/fs/root.rs`). A privileged role validated only by its sealed main
ELF path does not necessarily execute an immutable dynamic dependency closure.
The ordinary task test demonstrates the difference without replacing any
real dependency. A sealed static ELF still needs the complete genuine role code
and an appropriate trusted startup/IPC/lifecycle design; absence of PT_INTERP
alone is not browser qualification.

Legacy installed Minimal activates a DunitFS System backend read-only
(`kernel/src/fs/dunitfs.rs`). The stock installer explicitly rejects seeding
boot-authority paths into its System archive (`tools/install_disk.py::archive_entries`).
The test therefore does **not** make an installed cohort launch possible, assert
that a legacy filesystem is an authenticated complete engine closure, change the
interpreter policy, or prove SessionV1/DwmV1 (different admission and init profile).
The live fallback remains mutable. The actual `[DUNIT-ROOT] installed` marker,
not a command-line root choice, is required, and the stock ESP recovery archive
contains neither fixture probe nor dummy. No grant follows from these results.

## Exact native inputs and actual past runs

- Source repository at observation: dunit-os `2aaad547cabcb2766b2a0f618b4da3b5b9022388`;
  SDK/kernel source lineage `11dba33a6b84521d70632439bb29e1238e294103`, pinned stock
  dunit-musl `ecf96b8b191b2ce741bdaa476242c57d4c31b1b2`.
- Kernel in both actual guest images: SHA256
  `77d4868ee278825228198bf43b0bd8a1735fb07f1a959fcb6c2a580bd9ebd3af`.
- `userspace/ctests/wing_mutability_probe.c` SHA256
  `2f6a8429e3ade9c0545fc8bbf15bd660458203d03273a4627a67a2195e7cce98`.
- Genuine native Clang/LLD 23.1.5, stock musl libc/crt, native compiler-rt builtins
  and the independently qualified current POSIX socket facade candidate. The
  actual native static archive `libdunit_posix_sockets.a` is SHA256
  `759ae3e8a2b958db21e04bd577f5b227bf339ec0703cf63402fc77075548fd72`, exact
  candidate artifact (not a claim that the older OS submodule checkout produced
  that archive by itself). All compile/link input pins appear in the runner;
  no host libc or default-config linker fallback. ELF64 x86-64 ET_EXEC checked
  by unmodified userspace ELF checker: four LOAD segments, 312 symbols,
  64,272 bytes, SHA256
  `0a2e1907419773af3aeb21b57680db30b9a30f5187b45f53d68e93c24b03e6a6`.
- Dummy bytes are exactly `dummy-original\n`, SHA256
  `7494755bd82bfc6eefc880482a81adf312b615dd252a36b51a0c34c01e40dc3e`.

**Observed live control:** official `tools/qemu_test.py` development Minimal,
BIOS/TCG, combined with unrelated exact local packet/GIO and supervisor-client
fixtures. Actual ISO SHA256
`cadb7a7205532c8535cfb62a1f84d7ab22e3fafa50dccf47e1efa5bc1815532d`,
embedded initrd SHA256
`4648534b95ee8643464862e4660ef9c8d665eea6f062ee0f2100c160f419b336`,
combined manifest SHA256
`e0220f966cd7df0b61b5a45ef6af02306d7a54dac56fa624f63ea40575641c89`,
raw serial SHA256
`87e91485fcbefdb1f5784f2bc8495ee16d45a15b771962519b15c30a53d6e549`.
The separately retained original live-only manifest in repository tools
is SHA256 `cebab82dd9251b2873488bde8c515867b9eb59964aca26651250424675bbcde4`;
its requirements were included in that actual combined run, not a separately
claimed past live-only boot. Packed probe and both dummy files extracted exact.
Direct terminal parent asserts native launch-state `DENIED` (system-control
privileged); real native `posix_spawn` makes an ordinary child with explicit
empty environment. Child asserts `DUNIT_PROCESS_LAUNCH_ORDINARY` and negative
TCP open EACCES; checks original dummy bytes, sealed dummy O_RDWR denial EACCES,
then modifies exactly the first byte of the library dummy and checks all resulting
bytes. Actual parent reaps child Exit0, process exit0, clean VFS, harness exit0
and no forbidden markers.

**Observed installed control:** stock legacy installed Minimal, 256 MiB private
regular image, AHCI/BIOS/TCG, two vCPUs. Original installed manifest SHA256
`6c5bce5c51c83d24d1e0d082e6e42802ec38888e73eea72ff09468641e34bf48`,
serial SHA256 `2080cd6af8df798f7a6ffd1626b0a87432f64e0b4902525f6dc7f3c380a36df3`.
Stock recovery ESP initrd SHA256
`905395649377a108b248fa2f4e91c90b8b74c1adb36ecb896ba5a1a0349dccfc`;
probe and library dummy added ONLY to the verified read-only-on-activation System.
Actual root marker `installed system=read-only data=/persist tmp=volatile`;
ordinary parent and spawned child, TCP denial EACCES, installed library dummy
unchanged O_RDWR denial EACCES, child and parent exit0, clean VFS, harness exit0,
no forbidden markers. Entire disk SHA256 before == after
`f6e96651bf74fcfb9bcddc00a7e238b76c6076bb0cb0eeb58db70c7609cbcbb5`;
System partition SHA256 before == after
`227e8a3a835c568088cb4f71f74ebb9eb0a64e7b8f3a7b9f6b88c7c20428c225`.
Actual partition geometry (first LBA, sector count): ESP (2048, 294912),
System (296960, 65536), Data (362496, 159744).

Full original receipts and logs were retained separately from this source-only
change; no images, object files, binaries or raw logs are committed. The hashes
above describe observed runs, not promises of reproducible whole ISO/disk SHA.

## Developer replay

This standalone test belongs to a separately qualified native SDK artifact
set rather than the stock release build. It deliberately refuses changed exact
inputs/ELF; a later SDK update requires its own measured candidate receipt. It
never installs a runtime replacement. No new test is added to a release image
or default M6 matrix, and no existing Makefile/musl producer is changed.

From repository root, with the established build dependencies and the **exact**
LLVM23.1.5, stock musl + separately qualified native socket facade sysroot and
native builtins available:

```sh
python3 tools/test_wing_runtime_closure.py \
  --llvm-bin /absolute/path/to/LLVM-23.1.5/bin \
  --sysroot /absolute/path/to/verified-current-native-sysroot \
  --builtins /absolute/path/to/libclang_rt.builtins-x86_64.a \
  --prepare-only
```

This path was executed independently after moving the C source to its final
layout. The source-built native ELF is byte-identical to both guest-tested
inputs (same SHA256); actual `--prepare-only` passed. Alternatively use
`--fixture-elf /absolute/path/to/exact-verified-elf` (hash and ELF validation
are still mandatory) instead of all three SDK paths. This exact prebuilt
route also passed host preparation. Negative checks rejected a wrong ELF
(the dummy file) before overlay/QEMU, and a `/dev` workdir before directory
creation. Neither negative ran QEMU.

Remove `--prepare-only` to run both original marker contracts with strict
`tools/qemu_test.py` (no custom QEMU launcher). The wrapper alone orchestrates
the test: no raw QEMU commands. Optionally add `--firmware-dir` for an explicitly
selected QEMU BIOS directory; default acceleration is TCG; both lanes run with
no NIC. Use a private test working tree and do not run concurrently with another
`build/` user. The live developer image is built and its actual archive checked
for the exact probe and two dummy payloads. The stock `install_disk --no-build`
command repacks common build initrd/installed config; it can only target a
fresh private regular image underneath this test's new run directory. The
existing host `format_dunitfs` helper seeds only the two disposable installed
fixture files on System; no ESP, boot config or stock fallback mutation. The
harness requires actual root activation; complete disk and System digests
must remain unchanged. Preserve run directory receipts/serial for any failure.

The new combined *orchestration script* is host-preparation tested; its two
standalone QEMU invocations were not re-run as a new suite at this cutoff
because the shared build was occupied by another authorized release test.
The independently verified original live and legacy-installed witness runs
above are the actual guest evidence. No claim is made for UEFI, alternate
disk buses, SessionV1/DwmV1, a privileged dynamic role, TLS or a browser page.
