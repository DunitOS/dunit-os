# Native PBC stage verification

The Full developer image contains `/app/pbc`. The command is read-only:

```
/app/pbc --verify-stage ROOT MANIFEST TRUSTED_MANIFEST_SHA256
```

Prepare a local stage and manifest with the Dunit-PB host reviewer. The
operator must obtain the manifest SHA-256 from the independent reviewed
output, not from an untrusted stage. The manifest pin binds its plan, SDK and
ABI identities; the host checks these against independently chosen inputs.
The native verifier checks the same pinned bytes, own architecture target,
strict manifest schema, ownership conflicts, file types, complete directory
listings and actual file sizes and SHA-256 digests through existing read-only
FileCap handles. The stage must be quiescent; this is not an immutable snapshot
or an activation check. Native FileStat does not expose executable mode, and
this command does not prove running ABI identity, publisher authentication,
dependency compatibility or an atomic install. There are no filesystem writes,
new rights, scripts or executable launches.

The supported manifest subset is bounded ASCII JSON, at most 128 KiB, 128
packages, 512 files, 512 MiB payload, 64-byte path components and 16 components.
Unsupported documents are refused rather than silently accepted.

`python3 tools/fixtures/native_pbc/make_fixture.py NEW_SCRATCH_DIR` generates
original inert data and test markers. Its synthetic context hashes are not
qualification of real recipe packages. On a normal Full developer image use
`tools/qemu_test.py --build --initrd-overlay <dir>/overlay --markers-file
<dir>/markers.json --workdir <dir>/run --cmd-timeout 60 --boot-timeout 120
--timeout 420 --post-boot-delay 3 --settle 4`.

2027-01-01: an x86_64 native ET_EXEC (98,240 bytes) was built offline and
run in an isolated Minimal developer overlay with the release kernel under
BIOS QEMU TCG (q35, two CPUs, 512 MiB). All eight commands passed their
expected exit status and returned clean VFS handles: valid 3 files/4,782
bytes; refused tampered content, extra and missing files, bad pin, traversal,
wrong architecture and duplicate owner. No required markers were missing or
forbidden markers observed. No installation or physical test is claimed.

## Copy a verified candidate into a new directory

```
/app/pbc --stage ROOT MANIFEST TRUSTED_MANIFEST_SHA256 /persist/pbc-stage-NAME
/app/pbc --verify-stage /persist/pbc-stage-NAME/packages /persist/pbc-stage-NAME/review.json TRUSTED_MANIFEST_SHA256
```

This copies only into an exclusively created new direct child of `/persist`.
The name suffix is lowercase ASCII, digits, hyphens or underscores; the
whole leaf must fit 48 bytes and package-relative destination paths 120
bytes. The source and manifest must be quiescent; the destination parent
must not have concurrent writers. PBC validates the source and rejects
invalid paths before creating anything; while copying it streams and
checks each hash, explicitly syncs created handles and rereads all bytes.
The exact manifest is copied as `review.json` and package directories
under `packages`. No existing candidate is overwritten, no activation
record is created, and no new system permission is granted.

If interrupted, an incomplete fresh root may remain. Do not retry with the
same name or admit it into an active configuration. No automatic deletion
or rename is performed. Keep the externally obtained original manifest pin.
A live MemFS `/persist` is volatile and its Sync is a no-op; actual persistent
DunitFS requires a separate reboot/recovery test. This is not a protected or
immutable package generation and it does not install runnable applications.

Generate the separate staging controls with
`python3 tools/fixtures/native_pbc/make_stage_fixture.py NEW_SCRATCH_DIR`,
then use the generated `markers-stage.json` with the same QEMU harness and
its generated `overlay` on a disposable volatile Minimal/Full developer run.

2027-01-01: x86_64 offline release ELF and all 11 isolated Minimal BIOS QEMU
TCG live `/persist` controls passed. Invalid source overlap, tampered bytes,
wrong pin and invalid destination each left no candidate; a valid copy
succeeded, a different valid candidate with the same destination refused
`EEXIST`, and independent verification of the original copied tree returned
3 files/4,782 bytes. Both successful and nine refused executions released
all VFS handles. No required markers missing, no forbidden hits.

## Installed DunitFS v3 Data persistence fixture

Use the existing host Rust compiler, already built native PBC ELF in the
stage overlay archive, linked release kernel and existing Limine binaries:

```
rustc --edition=2021 tools/fixtures/native_pbc/gpt_fixture.rs -o <work>/gpt_fixture
python3 tools/fixtures/native_pbc/make_installed_fixture.py \
  --gpt-writer <work>/gpt_fixture --kernel <kernel.elf> \
  --stage-archive <stage-overlay-archive> --limine-dir <limine> \
  --out-dir <work>/new-installed
```

The fixture calls the actual kernel GPT writer against an in-memory block
backend, then exports only a new regular 192 MiB image. Existing host
installer helpers format and verify the ESP, System v2 and Data v3, with
inert prior candidate data. No raw device or production installed disk is
modified. The fixtures use the stock legacy installed-root path.

Boot that same file via the official harness twice, first with
`stage-markers.json`, then `reopen-markers.json`, using separate workdirs
and JSON results. Use `--disk <installed.img> --disk-bus ahci --accel tcg
--cpus 2 --mem 512M --qmp-transport stdio --boot-timeout 180
--cmd-timeout 90 --timeout 420 --settle 2 --json`. After each run use
`check_installed_fixture.py <fixture> stage|reopen --result <result.json>`.
A separate optional poweroff marker may be run alone. This is orderly
emulator stop and remount, not sudden-power-loss qualification.

2027-01-01: actual BIOS QEMU AHCI boot selected installed read-only System,
Data at `/persist`. All five stage commands and three reopen commands passed,
including independent pin verification of the preserved prior and new
candidate files. On both runs native fsck reported clean generation 15,
22/22 nodes, zero issues, both superblocks and slot CRC valid. Offline
verification found identical System and ESP bytes throughout, Data changed
from generation 1 to 15 during staging, then was byte-identical after the
read-only reopen. No physical PC, UEFI, publisher trust, active-generation
selection, package execution or interruption-safety claim is made.

## Historical real zlib package byte review

`make_cached_zlib_review.py` is an optional read-only fixture generator for a
locally retained zlib 1.4 Dunit-PB package. It runs the existing metadata
resolver and host stage verifier, not the package build script. Supply the
current Dunit-PB checkout, the retained artifact `system` prefix, the
historical Wing selected-files inventory and its recovered cache manifest,
and an independently selected local SDK tree. These files are local test
inputs; absence of the original cache is not a reason to synthesize outputs.

```
python3 tools/fixtures/native_pbc/make_cached_zlib_review.py \
  --pb-root <Dunit-PB> --artifact-system <cached-system> \
  --artifact-inventory <expected-selected-files.json> \
  --cache-inventory <candidate-prefix-manifest.json> \
  --sdk-root <selected-local-sdk> --out-dir <work>/review
```

The five files (266,850 bytes) must match the pinned original source revision
`99623ef7097352da7993ba614161fd6a311e046e`, package proof and pkg-config
receipt for native zlib 1.4, and both retained exact historical inventories.
The SDK and ABI inventory hashes are separate current *review-context*
identities. They are neither the historical build key nor evidence of binary
compatibility with the current OS. The original musl revision remains recorded
in `review-context.json`. The fixture does not obtain, execute or install code.

To qualify byte placement on installed DunitFS, place the generated `stage`
contents under `/pbc-test/good` and the generated `review.json` under
`/pbc-test` in the same disposable Minimal overlay with `/app/pbc`. Pack
using the existing initrd tool, then run `make_installed_fixture.py` and both
stage/reopen gates above. The previous and new candidates remain inert data.

2027-01-01: actual cached zlib (all five recipe artifacts) matched the host
review and exact pinned manifest. One-byte corruption of a separate archive
copy was refused by the host verifier. The same 192 MiB installed AHCI
fixture with the release PCI-discovery kernel completed both native gates:
five stage and three read-only reopen commands, 266,850 bytes verified,
prior candidate preserved, no missing/forbidden markers or leaked handles.
Native fsck reported clean generation 23 and 32/32 nodes on both boots;
System and ESP remained byte-identical, and Data remained byte-identical
across the read-only reopen. No fresh package build, publisher trust,
activation, execution of zlib, or current SDK/ABI compatibility is claimed.

## Pinned generation journal (inert selection and rollback)

The native PBC developer command supports an append-only generation selection
journal separate from each verified candidate. The operator must supply an
independently trusted manifest and current-head pin; `none` is accepted only
for a genuinely empty control directory.

```
/app/pbc --init-generations /persist/pbc-generations-NAME
/app/pbc --activate CONTROL /persist/pbc-stage-A MANIFEST_PIN none
/app/pbc --activate CONTROL /persist/pbc-stage-B MANIFEST_PIN HEAD_A
/app/pbc --current CONTROL HEAD_B
/app/pbc --rollback CONTROL /persist/pbc-stage-A ORIGINAL_MANIFEST_PIN HEAD_B
/app/pbc --reconcile CONTROL EXPECTED_BEFORE EXPECTED_AFTER
```

The command computes canonical numbered records (64 maximum) with the
previous record SHA-256, candidate path and manifest pin. A selection must
name a fresh verified candidate; rollback must reference a previously
selected candidate and its exact original manifest. It never rewrites or
deletes a record, candidate or application file. Publication creates a fresh
`pending-NNNNNN` file, syncs and reads it back, moves it to the new absent
`commit-NNNNNN` name, syncs control and independently rereads both the selected
and preceding candidate. On an uncertain Move or Sync status, the caller
must reconcile exact external before/after pins after recovery; incomplete
or invalid pending records are retained and fail closed. No blind retry.

The control area is still an ordinary writable Data directory; it is not an
exclusive system-managed namespace. External pins and quiescent files are
required. No loader, PATH, `/app`, `/system`, package execution or boot
activation changes. No publisher signature or running ABI check. The
protected manager/launch integration is separate work. The native command
cannot identify filesystem version; persistence is qualified only in the
installed DunitFS v3 fixture, not volatile live `/persist`.

For native tests, build the release PBC ELF and create the fresh installed
fixture above. Before any VM boots, run `prepare_generation_fixture.py
<fixture>` to seed distinct inert A and B candidates and separate pending,
collision, partial and corrupted-record controls. Run `generation-markers.json`
and `generation-reopen-markers.json` on the same disposable regular image
using the existing AHCI QEMU harness. Allow at least 1200 seconds for the
24 first-boot terminal commands. After each run use
`check_generation_fixture.py <fixture> stage|reopen --result <result.json>`.
This verifies actual record hashes from the CRC-checked V3 journal as well as
complete System/ESP hashes and unchanged Data on read-only reopen. Seeded
partial/pending records exercise reconciliation logic, not real power loss.

2027-01-01: the new x86_64 PBC ELF was compiled offline against exact
1799b2c source ABI and run on the independently recovered COM1 regression
kernel (SHA-256 `b688be19ead6ec792fed6d0b517704ec736e5bfaf49b365518f0b2d38a25fd76`),
not on a freshly rebuilt latest kernel. All 24 installed BIOS AHCI stage
commands and five same-disk reopen commands passed with clean handles.
A→B→A selection persisted across reboot, stale/invalid pins, wrong rollback,
tampered bytes and incomplete records were refused. A complete preseeded
pending record was reconciled. Native fsck showed generation 12 and 40/40
nodes clean on both boots; offline exact journal records matched independent
pins, System/ESP unchanged, Data byte-identical across read-only reopen.

## Scoped managed PBC transactions

The existing generation and copy operations have a capability-rooted form.
The opt-in [native managed PBC fixture](../native_managed_pbc) exercises the
actual PBC worker with separately attenuated store/source/manifest capabilities.
Production init/service integration and OS activation are distinct gates.

The [installed protected terminal PBC profile](../native_pbc_production) now
runs the same scoped workers through the ordinary feature-off kernel, real
init and DSH; see its independent production-path gate and limitations.
