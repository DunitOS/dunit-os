# Mixed native C++20 worker workload

This additional installed-SDK CMake project crosses a native PIE and a
versioned user DSO, with an internal-archive variant for static linking.
One worker is created by the bridge and one by the executable. Real
`std::thread`, a mutex/condition-variable handshake and an atomic
release/acquire rendezvous share one fixture-private C++ state. The
condition variable observes a timed interval during which a notification
of the unchanged atomic gate cannot release a worker. Both workers are
joined. The bridge compares its `std::chrono` system and monotonic clock
samples with real `clock_gettime` brackets from its separately compiled
C translation unit. This does not claim specific kernel futex parking.

The filesystem variant also uses real `std::filesystem` operations:
one exclusive process-specific `/tmp` directory, two distinct records
created by workers, rename and file size, directory enumeration and
exact readback, followed by removal of known owned files and directory.
The fixture neither touches a preexisting directory nor does a
recursive remove. It does not claim file times, symlinks, permissions,
disk-backed behavior, locale or timezone data.

## Exact package variants

| Native cell | libc++ package | Expected fixture output |
| --- | --- | --- |
| static with filesystem | existing explicit static `build_libcxx.py --filesystem` | worker/clock and filesystem markers |
| dynamic core | existing shared core libc++, no filesystem | worker/clock marker only |
| dynamic with filesystem | [separate opt-in shared filesystem package](libcxx-shared-filesystem-opt-in.md) | worker/clock and filesystem markers in a dedicated current-pin boot |

The published shared core intentionally has no filesystem operations.
The separate recipe variant requires real upstream PIC directory/operations
objects, an enabled libc++ config header, and strong out-of-line
filesystem definitions in the versioned native shared library. It does
not change the core package or add a runtime dependency. The fixture
additionally requires strong out-of-line filesystem imports in the
dynamic bridge. Providing alternate POSIX-only helpers, headers without
implementations or a host runtime library cannot qualify that cell.

## Explicit musl lineages

`--runtime-lineage` is mandatory. The verifier does not infer a family from
SONAMEs, arbitrary caller-supplied libc hashes, or a mixture of packages.
Use matching LLVM source 23.1.5, SDK, builtins, native ABI and unwinder
from that lineage. In both cases the sysroot's static libc archive and the
byte-identical `libc.so` and interpreter are pinned independently:

| Lineage | `libc.a` SHA-256 | `libc.so` and interpreter SHA-256 |
| --- | --- | --- |
| `stock-da0463d6` | `650d3c6f83b53015febd288b7f3d68941617e3a02fc401c90fc39e01dd3056dc` | `aa7bfc975702613a8b50a65e81ddf36f20abbeeeb6e48b787b441f44cefe6dfa` |
| `native-tls-7492af8` | `5d7b25547537849f735c0bea1eca5dd7876480eb5d9e253a0ac08ad9f4e417e9` | `88f2a0b6834a7ef3edf0d6b604d080e99c0db62befd85d657bd4781bb5b71163` |

For `stock-da0463d6`, do not supply a paired profile. Its stock provider
and selected ABI must not contain or claim the newer TLS forwarding path.
For `native-tls-7492af8` (the current musl family), also supply the other
installed project profile via `--paired-profile`: the filesystem-enabled
static profile for a PIE cell, or the shared **core** profile for the
static cell. Both profiles must select the same SDK sysroot and builtins
library/receipt. The verifier checks the actual libc providers and both
strong libc++abi forwarding paths using the same symbol predicates as the
[separate native TLS qualification](native-cxx-tls.md). Both ABI receipts
must explicitly record `native_tls_destructors: true`, and the shared ABI
receipt must name the exact paired static ABI archive as its build input.
Build the current optional shared filesystem package separately; do not
use the core or old filesystem package as a stand-in. These host checks
are not a substitute for its separate packed-image and guest proof.

This worker does not use a nontrivial `thread_local` destructor or test
cross-DSO exceptions, RTTI, constructor/destructor order or dlopen lifecycle.
The standalone C loader regression is an independent boot, not a feature
of this worker. Selecting a TLS-aware runtime is a provenance check,
not evidence that this worker exercised TLS destruction.

## Build and audit with the installed SDK

Use the [installed cross-file recipe](../sdk/cxx-runtime-project.md)
with the source root `tests/fixtures/cpp20-runtime-workload`, an isolated
`$OUT`, the respective packages, the verified LLVM bin and separate
generated profile/build directories. For CMake set
`-DDUNIT_WORKLOAD_FILESYSTEM=ON` only for a filesystem-enabled cell.
Do not enable `DUNIT_WORKLOAD_HOST_CONTROL` in a native build.
After a native build, run:

```sh
python3 tools/sdk/runtime/verify_runtime_workload.py \
  --mode "$CELL" --image "$BUILD/cpp20_runtime_workload" \
  --runtime-lineage "$LINEAGE" \
  --project-profile "$PROFILE/runtime.json" --llvm-bin "$DUNIT_LLVM_BIN"
# For native-tls-7492af8, also pass --paired-profile "$PAIRED_PROFILE/runtime.json".
# For dynamic cells, also pass --bridge "$BUILD/libdunit_runtime_workload_bridge.so.1".
```

The audit resolves the selected project profile and checks the same exact
SDK inputs as the installed driver: runtime receipts and actual builtins,
libunwind, libc++abi and libc++; the filesystem setting in the package
receipt must agree with the generated header. It checks the binary's ELF
interpreter, link closure, W^X/RELRO/NOW and unwind headers as appropriate.
It checks that the PIE imports the three bridge entry points and the atomic
notify path, and that the versioned bridge defines those entry points and
imports the global-table atomic wait, condition variable and native clocks.
The static executable must contain the corresponding definitions. Keep
the installed driver's link trace: a matching profile and ELF symbols alone
do not prove which inputs were used in an earlier build. Put the static
executable in the overlay at `/app/cpp20_runtime_workload_static`, and
the dynamic core executable at `/app/cpp20_runtime_workload_dynamic`.
Stage its verified bridge,
libc++.so.1, libc++abi.so.1 and libunwind.so.1 in `/system/lib`.
Use a verified Full Terminal image containing the selected family's musl
and interpreter. An old stock image and the current image are not interchangeable.

Use `tools/qemu_test.py` with
`tools/cpp20_runtime_workload_markers.json` on a verified compatible
Full Terminal image. The separate dynamic-filesystem cell uses
`/app/cpp20_runtime_workload_dynamic_filesystem` and
`tools/cpp20_runtime_workload_shared_filesystem_markers.json`; its
alternate libc++.so.1 must not replace the core library in another
fixture's overlay. Do not mix the two providers of the same SONAME.
Before either guest, rerun the artifact audit with
`--iso "$ISO" --iso-sha256 "$ISO_SHA256"`. It checks actual bytes in
`/boot/root-archive.bin`, not just names or SONAMEs: the relevant fixture,
bridge and LLVM DSOs for a dynamic cell, the paired core LLVM DSOs for the
current-lineage static cell, and both selected musl paths. A result without
`packed` is only the pre-packing artifact audit. Retain the ISO
and embedded hashes, original serial, guest exit codes and clean handles.
Run the unchanged `tools/m6_ldso_markers.json` alongside the C++ static
and PIE/DSO cells on the same compatible Full runtime before making an
integrated loader claim. The worker suite is not a replacement for it.

## Current-pin native qualification

Two fresh QEMU 10.0.13 TCG BIOS/q35 boots (4 vCPUs, 512 MiB) used the same
immutable **Full SDK Terminal** ISO without boot-smoke tests. The donor was
stock `88f1fcc0f7bcd0bcb8394a68e833b8a85aad4716` with current musl
`7492af8fcdc070c546769403091930f7b55add76`. The mixed fixture used the
relocated, sealed SDK from source `0fca62f0242bab90d6d81ba4e27473bd453cb5e2`
and Clang/LLD 23.1.5, with the exact current libc inputs and matching
LLVM runtime receipts. This is not a new SDK distribution.

The embedded Live and ESP archives contained 726 exact stock entries and
six exact overlay files. The stock C UI archive (`6d2b21eb…`) is the Full
producer's output, not the SDK host archive (`ad92f02a…`); neither enters
these workload links. `libc.so` and `ld-musl-x86_64.so.1` matched the current
pair above. Both packed C++ verification orientations checked the actual
ISO and same native ELF closure.

| SHA-256 identity | Value |
| --- | --- |
| Corrected fixture `main.cpp` | `a428cc169e96b2a9dbcbb736aaf5e99e6122dfba8b273f1c4e62254dfa9867f0` |
| Static filesystem ELF | `b991d7c16c84b45eff8f2985720dc743c8cec39f5d2bc1b0da33558abba98d74` |
| Core PIE ELF | `ff6d713b487f0bac8d51e4698048e0a8225c586ba07ad43edb67775a1816a41e` |
| Versioned workload bridge | `184f4527479f5772ba776589f2cddf51cad5c33ba6615d271a2a11702c80dffa` |
| BIOS Full SDK Terminal ISO | `30c64c326813cbbf22376b82387e5dcaa55674e58cc0c161e788ffd8d99d0541` |
| Actual Live and ESP-embedded root archive | `016f82e6c8da00e96d5bcff775d80a62779c42a6ebdf102117ae5a5fd20c2f30` |
| C++ raw serial / harness JSON | `39c0fb82033f3dfb9296e7c49c595fad71ef5300ffa24f65a3a8aa640e7643da` / `1916194b4b07fcf7a0a75783845a9ee48ff1503f08d224bc2174dc3c3cd9045c` |
| C loader raw serial / harness JSON | `ea64dc25abc0afb4a2e45496609c49e2884e8f7878daebb7428fa352b61782f3` / `5588bb99a8613c2da2515259bebd4ad2e95d9e0ca35027b3bd5a03c16598fef9` |

* **C++ boot:** the original [two-command manifest](../../tools/cpp20_runtime_workload_markers.json)
  verified the separate static PID 2 and PIE PID 5 scopes. Each joined two
  workers, emitted contiguous synchronization and clock success, exited 0
  and left clean VFS handles. Static alone verified the exact two record
  files, rename, enumeration, byte readback and directory removal. The PIE
  ran with shared filesystem disabled. No post-ready user fault occurred.
* **C loader boot:** the unchanged [M6 manifest](../../tools/m6_ldso_markers.json)
  verified its nine required markers. The only post-ready user fault was
  the expected RELRO write fault in child PID 7, followed by the matching
  signaled wait. Parent PID 2 exited 0 with clean VFS handles. This is the
  current Live loader regression, not earlier-release compatibility or
  disk-root qualification.

The first packed run remains a strict failure: static exited 0, but its
formatted success string was split across two serial records. The original
scoped marker did not match, so the PIE and C loader were not run on that
ISO. The corrected fixture emits each complete success line with one
checked stdout write. No marker or gate was changed. The previous ISO
`902195f664d5459cc7513ab984f2486e2bbe8e9474871095fc5b19a1b3aef12f`
and its negative serial
`77aec33df4b39fe39ab7b08a3d53b52e6c2c4f3ea2f42e8528ce8833297ebb22`
remain distinct evidence; only the two workload ELF bytes changed among
732 entries in the corrected ISO.

This qualification is specific to the static filesystem and shared-core
worker cells and the separate stock C boot. It does not qualify shared
filesystem, the wider integrated C++/POSIX workload, C++23, timezone data,
KVM or physical hardware.

## Separate shared-filesystem native qualification

The optional `dynamic-filesystem` cell was built from exact source
`197bb82f6cb2495d9692694b9aade7c216c010b2` using the same installed-SDK
link context, Clang/LLD 23.1.5 and current musl family above. Its Full SDK
Terminal stock payload reused the byte-verified no-smoke donor compiled
at `88f1fcc0f7bcd0bcb8394a68e833b8a85aad4716`, not a new SDK distribution.
The new provider used 44 native PIC objects and a filesystem-enabled
configuration header. Its five checked C++ exports match strong imports
in the versioned bridge: directory creation, file size, rename, removal
and the directory iterator constructor. No compatibility stubs were used.

The exact [filesystem-only manifest](../../tools/cpp20_runtime_workload_shared_filesystem_markers.json)
ran one command in a fresh QEMU 10.0.13 TCG BIOS/q35 boot (4 vCPUs,
512 MiB). The actual Live and embedded ESP archives contained 726
unchanged stock entries and five overlay files: one filesystem PIE, its
bridge and the three LLVM DSOs. The filesystem-off libc++ provider and
bridge are not present. The paired static profile was a host-side
provenance input only. Static, shared core and the C loader were not run
again in this image.

| SHA-256 identity | Value |
| --- | --- |
| Filesystem PIE ELF | `72315b1e3f02951f1a33a43a65afdcbfbd76fecff87585b745dddeb379abee42` |
| Filesystem workload bridge | `4db9bf31839a6a36b3f0458120cbd9589f1d2557860a11fada8afee5f6d00d5c` |
| Filesystem-enabled `libc++.so.1` / producer receipt | `3b3edf91b15e2ea67a83c746a3d4fc66ac1a26a139edbdb5fdf095e9fd4a76a7` / `ec8b69fc35e04f34d799aaa26196fa84ab0978d8f02459d373d7d91c73e8fb6a` |
| Actual Full SDK Terminal ISO / root archive | `b2c0065b4174d5355ec86fbb6dee7d8795318f1309a9c0e8ce0c0b819ed6efd3` / `8c8caff7fa144062d58535175a27fde8e017c8ed1c05d0b467ef02391743fe61` |
| Guest raw serial / harness JSON | `c25135bb6815a2b2b3695a069644f637b53d8f89e49949562f6065084c0e753a` / `c378e1cc1899d48e0b99d988e2f58c254ed3a9ecd3512d115c73bceb85f2b778` |

PID 2 joined both workers, emitted both complete records in its own
command scope and exited 0 with clean VFS handles and no user fault.
The worker verified exact bytes in two files in its own newly created
`/tmp` directory, then removed both files and the directory. This is
not a disk, permission, symlink, timestamp or timezone qualification.
The production fixture/manifest and filesystem-off default are unchanged.

## Host-only control

With a host C/C++ toolchain, configure with
`-DDUNIT_WORKLOAD_HOST_CONTROL=ON` plus an explicit mode
(`-DDUNIT_RUNTIME_MODE=static` or `dynamic`) and filesystem option.
These are real workload/source control runs on the host library, not
Dunit native package or guest acceptance. The native recipe is still
gated by its own qualification.
