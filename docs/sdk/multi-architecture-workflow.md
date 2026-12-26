# Portable native SDK applications: proposed build and deployment contract

Status: design, not an implemented SDK or ARM desktop release. One developer
project should produce and exercise native x86-64 and AArch64 applications
without two manually maintained projects, commands or manifests. It does not
make either machine's instructions executable on the other ISA. POSIX is source
compatibility through the native adapter, not a Linux binary ABI.

## What already exists and what is missing

- `tools/cargo-dunit` delegates to `tools/dunit_cli.py`. `project()` resolves the
  one Cargo binary using Cargo metadata and validates `dunit.toml` v1; `build()`
  currently uses hardcoded `FLAGS` for `userspace/x86_64-unknown-none.json` and
  collects one actual Cargo executable. `boot()` copies one ELF to an explicit
  `/app/<binary>` overlay, writes normalized manifest metadata and drives
  `tools/qemu_test.py`. Its CLI/TUI and GUI marker contracts are already different
  and must remain real. Ordinary `new`, `build`, `run`, `test` are the right SDK
  entry points, not another parallel SDK.
- `tools/dunit_manifest.py` and `runtime/dunit-app-manifest` reject unknown v1
  fields. Application ID, kind, binary, name, icon and declarative capabilities
  are shared, and the installed manifest and logical launch path are already
  architecture-independent. An icon names installed bytes, not a host file to
  copy implicitly. Neither the catalog nor metadata grants rights.
- `userspace/minimal-aarch64.mk` already compiles the four Minimal native Rust
  applications with `aarch64-unknown-none-softfloat`, 4 KiB maximum LOAD
  page alignment and non-executable stack flags, into independent directories.
  `libdunit/src/native_syscall` selects the two genuine register bridges; the
  SDK entry macro already uses target C calling conventions. The existing
  `check_userspace_elf.py --arch` validates the ELF machine/profile, and the
  actual shared loader's bounded static admission is separately testable using
  `tools/test_arm64_elf_plan.rs`. Build validation is not runtime admission.
- `tools/dual_arch_smoke.py` already produces a common boot medium with distinct
  native kernel/archive payloads and selects the corresponding boot path. The
  actual DUNITRD1 format remains one ordinary path-to-bytes map per archive.
  Do not embed both ELF variants under the same VFS executable path. The
  existing `pack_initrd.py` copies explicit overlays as data; declared programs
  use host `strip`, which is not an implicit AArch64-capable tool.
- ARM currently has genuine private, feature-gated native EL0/VFS/owner,
  register, deadline, stream and scoped-file/wait proofs, not a released
  general process/terminal/GUI session. `arm64_el0_probe_image.py` and
  `minimal_app_smoke.rs` deliberately admit explicit bounded archive selectors.
  `qemu_test.py` rejects ARM terminal commands, interactive/session actions,
  x86 peripherals and ordinary build paths without explicit ARM media/readiness.
  Those checks must not be bypassed to make a public SDK run succeed. Complete
  general ARM process admission, syscall semantics, lifecycle, service and
  display/input qualification are prerequisites to enabling corresponding
  application kinds. Private owner grants are not ambient filesystem or GUI
  privileges. ARM dynamic/TLS/interpreter profile is unqualified.
- `tools/sdk/bundle.py` is the reproducible relocatable **SDK distribution**,
  not an application package. Its v1 layout currently advertises one x86 target,
  copies the x86 Rust target JSON and requires x86 musl/C toolchain files.
  `tools/dunit_sdk.py`, `tools/sdk/templates`, `tools/sdk/dunit_cxx*.py`, the
  musl/TCC forks and libc++ profiles are x86-oriented. A single shared Rust source
  graph is fine; two target sysroots will ultimately be required for C/C++.
  A compiler, SDK source bundle and application deployment package are distinct.

## SDK workflow and artifact selection

Retain existing application manifest v1. The developer writes/configures one
application; `cargo dunit build` should default to both native static profiles
as soon as the real host build/ELF matrix is qualified, even before general ARM
runtime support. It produces one complete host artifact set, not two projects.
`run` and `test` should use that set and drive both native guest backends by
default **when that application kind's native runtime is qualified**, with
separate clean scratch run environments and independently checked result/exit/
test-count. An explicit one-target debugging option is useful but must be
labelled single-target, not a portable build. During bring-up, expose real
status: an ARM build-only artifact or scoped private fixture run is not an ARM
application session, and a requested native run with no supported runtime fails
with a concrete diagnostic. Existing x86 runs remain available, explicitly
labelled x86-only. Do not silently drop an architecture or substitute a host
build. Successful cross-compilation is never enough to flip the run/test default.

Proposed host-only output layout (not a change to `dunit.toml` or disk format):

```
<immutable build generation>/
  dunit.toml                         # one normalized v1 application manifest
  artifacts.json                     # generated host artifact index
  payload/x86_64/<binary>             # static native ELF machine 62
  payload/aarch64/<binary>            # static native ELF machine 183
  resources/                         # optional explicitly selected common bytes
```

The index records exact architecture/profile, target triple, bounded regular
relative filename, SHA-256, byte length, existing public ABI digest and
manifest digest; include compilation/toolchain/lockfile provenance (not a
promise of reproducible bytes). Resolve Cargo metadata once, build into
architecture-specific output/cache paths, collect *exactly* the reported bin
or test ELF for each target, validate type/ABI/ISA/entry/LOAD/stack using the
existing host checker and actual loader-admission fixture, then hash the exact
published bytes. Never reuse an earlier target's binary when the other build
fails. Validate/stage the whole set before publishing a new immutable generation;
keep the previous good generation unchanged on any missing or failed target.
Hash integrity is not publisher authenticity or authorization.

One application installed on a **particular** running machine chooses that
machine's variant automatically through trusted target/media identity (or the
userspace installer's compile-time native architecture when a native installer
is qualified), not a mutable app-provided architecture value. The final ELF
machine check still verifies the actual bytes and the kernel loader remains the
authority. It receives ordinary `/app/<binary>` plus the existing normalized
`/system/share/dunit/apps/<id>/dunit.toml`; its desktop identity, logical path,
launch arguments and capability declarations do not change between ISAs. For
multi-architecture boot media, use the existing two native root archives. An
offline universal application package may carry both variants, but a normal
installation/download needs only its selected ISA and the common bytes. No
second kernel launcher, app-ID table in the kernel or DUNITRD1/DunitFS format
change is needed for host staging. Updating the installed app mechanism itself
requires its own qualified transaction and authority review.

## Small packages and resources

Observed local native ELF artifacts, decimal bytes, **not** a fresh same-source
paired benchmark: x86 files were built earlier than the ARM files. Gzip-9 values
are independent deterministic host compression of exact existing bytes (mtime
zero); they do not represent implemented app packaging, network transfer or
installed storage. Each row is an x86/AArch64 pair of actual ELF machine IDs.

| Minimal app | x86 raw | ARM raw | x86 gzip | ARM gzip |
|---|---:|---:|---:|---:|
| calc | 29,488 | 38,504 | 13,169 | 16,059 |
| dsh | 132,144 | 150,528 | 59,331 | 63,952 |
| dufetch | 40,216 | 48,696 | 17,277 | 20,068 |
| fsck_dunit | 26,488 | 34,800 | 11,460 | 14,195 |
| Total | 228,336 | 272,528 | 101,237 | 114,274 |

Both payload sets total 500,864 raw / 215,511 independently compressed bytes,
excluding metadata/resources. Real ARM GUI binary execution remains unqualified;
a previously staged x86 native `gui_calc` ELF was 1,267,912 raw / 509,902 gzip.
Existing GUI Cargo profiles already use `opt-level = "z"`, fat LTO and one
codegen unit; Minimal crates have no specific release profile. The native SDK
already uses optional GUI dependencies, and the existing x86 initrd packer
strips declared executables while retaining host originals for diagnostics.
These observations identify opportunities, not a measured improvement.

1. Share explicit architecture-neutral resources by verified content identity
   in the **host package**, with one descriptor set and independent compressed
   architecture payloads. Validate bounded compressed/uncompressed sizes and
   digest of exact decoded bytes before publication. Selective installation
   should never unpack/download the foreign ELF where the carrier supports
   separate objects. The offline whole package necessarily still includes both.
   No storage dedup, network-byte savings or common asset sharing is claimed
   until measured in a real package/installation.
2. Evaluate a measured size release preset on identical source/lockfile/SDK:
   `opt-level=s`/`z`, thin/fat LTO, codegen unit choices, dependency features,
   section GC and an appropriate target-capable strip tool. Preserve valid
   GNU_STACK/PHDR/LOAD, separate debug/build-ID records from install payload,
   and verify exact stripped ELF against the existing runtime loader. Do not
   force a slower GUI or lose diagnostics just to win a raw-byte metric.
3. Shared runtime libraries can reduce duplication only **within one ISA**,
   after stable native library ABI, loader/relocation, TLS, versioning and
   capability/lifetime behavior are qualified. Existing Rust `rlib`s are not a
   stable shared Rust ABI. No foreign ISA machine code or fixed native object
   layouts are shareable; static first, dynamic profiles later.

Optional future resource graph (proposal only): normalized declarative host
resource list, scoped to an app ID, typed image/icon/font/style/data entries,
explicit dependencies/paths, unique content hashes, no cycles, bounded count
and bytes. Resolve it into existing explicit overlay paths, never permit an app
to overwrite another app's manifest/ELF, boot services or system policy by
claiming a path. Keep application v1 parser unchanged until format ownership is
approved. A resource descriptor does not grant filesystem access; actual
native handle/capability rules apply. Theme and widget engines keep their
existing parsers. Shared application state uses portable explicit serialized
formats owned by that app, not native pointers, handle numbers or C/Rust memory
images; no new state authority is inferred from common app identity.

## Ordered qualification gates

1. **Host static Rust matrix**: factor the existing CLI target profile into
   checked x86/ARM build descriptors, independent Cargo caches/output,
   architecture-aware ELF checks, complete index publication. Dual compile real
   CLI/TUI/GUI sources, mark unsupported runtime kinds build-only, test second
   target failure, wrong-machine/missing artifact, stale output, hash mismatch,
   duplicate/traversal/symlink, ABI drift, offline relocation and single-target
   diagnostic. Reuse SDK tests and `tools/test_arm64_elf_plan.rs`, not a second
   loader. No public ARM session claim.
2. **Native run/test adapters**: first prove the same bounded Rust executable
   behavior and test count on x86 ordinary terminal and actual existing private
   ARM owner with explicit prerequisites, separately identified. General ARM
   native process/env/cwd/FD/filesystem/task exit/interrupt service, loader and
   ARM console must mature before ordinary CLI/TUI dual run is supported; no
   simulated console or inherited ambient grants. Reuse the official harness,
   then add native GUI only after actual compositor/input/display/service and
   process isolation qualify. Test explicit unsupported features and negative
   exit/fault, not just readiness. Run telemetry/hash/exit status per ISA.
3. **Transport/distribution**: extend the standalone SDK layout following its
   verified offline relocation/manifest tests; include target metadata and one
   shared source graph, separately qualified target sysroots when ready. Build,
   verify and stage one app set through existing archive/installer paths;
   measure bytes actually selected, transferred, decoded and installed. Reject
   wrong architecture before install/execute, prove rollback leaves installed
   state intact, and compare exact portable resource/state data across targets.
4. **Size gate and C/POSIX expansion**: produce reproducible same-input size
   report: per-ISA code/LOAD/raw/stripped/debug/compressed bytes, common resource
   bytes, offline whole package and selected-device installed/download bytes;
   use actual app functional tests, native timing and memory baselines before
   choosing optimization. Prove native ARM C CRT/syscall/error/TLS/static
   behavior and separate sysroot/cross files before extending C/C++ default.
   Existing Dunit musl/POSIX adapters preserve native capabilities; no Linux
   syscall compatibility or Android/Linux host binaries are implied. Dynamic
   ARM linking, common same-ISA runtime and public package/installer format are
   individually gated contracts, not required for first static Rust build.
