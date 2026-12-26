# Dunit OS Platform Evolution Roadmap (Dynamic Runtime, Performance, Storage & GPU)

Dunit's platform goal is to build and run large, multithreaded native C++20 and
Rust applications on x86_64 with a dynamic runtime, bounded memory usage and a
responsive desktop. The first target is a reproducible native workload that uses
the shared runtime, runs from the installed system volume and exercises the desktop.

The [technical roadmap](DUNIT_OS_TECHNICAL_ROADMAP.md) owns system, SDK and
application milestones. The [performance roadmap](DUNIT_OS_PERFORMANCE_ROADMAP.md)
owns OP0–OP9 measurements and budgets. The
[bare-metal roadmap](DUNIT_OS_BARE_METAL_ROADMAP.md) owns physical system and
device qualification. Public contracts follow the [native ABI](abi/README.md)
and [contributor boundaries](.github/CONTRIBUTING.md#safety-and-compatibility).

## Target Outcome & Ordering

| Stage | Status | Remaining acceptance |
| --- | --- | --- |
| P0 — Runtime | Dynamic C loader and selected POSIX features tested | Reproducible C++20 SDK, release compatibility and a native integration workload |
| P1 — Performance | OP3–OP7 complete | Close the remaining performance stages and budgets in the OP roadmap |
| P2 — Storage | Demand paging, shared cache and OOM recovery tested | Boot from DunitFS and run disk-backed executables and shared libraries under memory pressure |
| P3 — Display | 2D backend, shared scanout, fences, cursor and compositor promotion implemented | Complete the same desktop scene on VirtIO-GPU and software fallback |
| P4 — Services | Native file dialogs and typed transfers available | Qualify the independent services and porting adapters listed below |

## Native application portability (design goal)

The native SDK should make x86_64 and AArch64 application delivery the default,
not a manual porting step. Preserve a single developer project and automatically
produce architecture-specific native executables with shared application
metadata and resources. A normal package build must not silently omit either
architecture; the launcher must select and validate the matching executable.

- [ ] Define a versioned package/build contract and inventory target toolchains,
  runtime/SDK dependencies, architecture-specific libraries and launch support.
- [ ] Implement a standard SDK build path that cross-builds both targets from
  one project, reports architecture-specific failures clearly and produces
  reproducible outputs with a common identity and shared resources.
- [ ] Validate and select the native variant at launch without granting extra
  capabilities; reject missing, wrong-ISA or corrupted variants safely.
- [ ] Qualify the same SDK application package in actual x86_64 and AArch64
  guests. Extend runtime and GUI capabilities before claiming desktop parity.
- [ ] Define portable app-state APIs independently of machine-specific binaries.
- [ ] Measure installed ELF, compressed download and shared-resource footprint on
  both ISAs. Store architecture-independent assets once, compress variants
  independently and install only the selected variant by default. Keep debug
  symbols separately; evaluate LTO and unused-section elimination against
  functional and performance gates. Share runtime libraries only within a
  qualified native ABI and architecture. Full offline bundles may contain both.

Implemented preview: [dual-native CLI host build](docs/sdk/portable-preview.md)
compiles one existing Rust CLI project to two validated static ELF variants,
shares content-addressed assets and emits separately compressed deployable
payloads and symbol-bearing originals. The preview has native x86 terminal and
private ARM owner execution evidence for the same selected package. The default
CLI, release image and ordinary ARM session/launcher contracts are not changed
by this experiment. [Design and remaining gates](docs/sdk/multi-architecture-workflow.md).

The native SDK also has an optional [local resource ownership graph](docs/sdk/native-api.md#local-resource-ownership-observations)
for real File, Child and Pty wrappers. It observes operations and retirement
within an app; it is not an authoritative kernel-wide graph. POSIX adapters
retain their existing behavior. Future object and service types need explicit
native ownership and lifecycle qualification.

This remains a forward design goal, not an implemented universal launcher. Native
compilation is not transparent cross-ISA Linux binary execution. Keep POSIX
source compatibility and any Linux binary compatibility profile independent,
with their own explicit acceptance tests.

## P0 — Dynamic Linking, Runtime ABI & C++20 Toolchain

### P0.1 Complete Userspace Dynamic Linker (`musl ldso` on `x86_64-dunit`)

- [x] Load VFS-backed `ET_EXEC` and PIE programs with `PT_INTERP`, native fixed
  VM mappings for DSO segments, and W^X enforcement. The native C suite exercises
  `/system/lib/ld-musl-x86_64.so.1`, transitive `DT_NEEDED`, symbol relocation
  including `R_X86_64_COPY`, `PT_GNU_RELRO`, constructor/destructor order,
  `dlopen`/`dlsym`/`dlclose` and DTV-based dynamic TLS in multiple threads.
  [Loader tests](tools/m6_ldso_markers.json)
- [x] Build against a Dunit musl sysroot with separate static and dynamic ELF
  gates. The initrd packer includes `libc.so` and the interpreter in the `full`
  and DWM toolchain profiles when those files are staged. Minimal omits the
  toolchain payload. [Build](Makefile) · [Image composition](docs/build-images.md)
- [x] Check that the DWM release archive contains a self-contained musl loader
  and that Minimal excludes the dynamic runtime. Run the native loader suite
  from the development image in release CI.
  [Image verification](docs/build-images.md#verify) · [CI](.github/workflows/Build.yml)
- [x] Run the native dynamic loader suite from the installed development profile
  over AHCI and legacy VirtIO in SeaBIOS and OVMF with the ISO detached. The ESP
  supplies the MemFS initrd and DunitFS mounts at `/persist`.
  [Installed loader test](tools/test_installed_ldso.py)
- [x] Verify the published static Lua executable from DWM build 375 on the
  current kernel. The test checks the release ISO SHA-256 and the exact ELF
  bytes, then exercises file creation, write, read and unlink.
  [Static compatibility test](tools/test_previous_release_static.py) ·
  [Published prerelease](https://github.com/DunitOS/dunit-os/releases/tag/build-375-96402e16274a305132675ddd9b50768f41cb4c06)
- [x] Inventory loader candidates in a hash-pinned release ISO before native
  verification. Historical DWM build #375 had no `PT_INTERP` executable or
  dynamic musl runtime. Published builds #657 and #658 had no `PT_INTERP`
  executable in either ISO's root archive, even though their DWM images
  include the runtime.
  [Release ELF preflight](docs/verification/previous-release-dynamic-elf.md)
- [ ] Retain and run dynamically linked executables from a release that ships
  `PT_INTERP` payloads. Track upstream musl and broader release ABI work in
  [M6](DUNIT_OS_TECHNICAL_ROADMAP.md#m6--native-static-musl-and-c-toolchain).

### P0.2 C++20 / C++23 Cross-Toolchain (`x86_64-dunit`)

- [x] Bootstrap C++20 with Clang and LLD 23.1.5 and the Dunit musl sysroot.
  Verify the relocated header and link inputs, static `ET_EXEC` and a PIE
  with the native interpreter. Both modes ran concepts, `consteval` and a
  global constructor in QEMU.
  [SDK driver](tools/sdk/dunit_cxx.py) · [Guest checks](tools/cpp20_bootstrap_markers.json)
- [x] Generate relocatable CMake cross files for the static and PIE bootstrap
  profiles; build a mixed C/C++ project with an internal static archive.
  [SDK generator](tools/dunit_sdk.py) · [Fixture](tests/fixtures/cpp20-sdk-project)
- [x] Generate relocatable Meson cross files for the same bootstrap profiles.
  The mixed C/C++ archive fixture passes the native static and PIE ELF gates
  and runs both variants in QEMU TCG.
  [SDK guide](docs/sdk/standalone.md) · [Fixture](tests/fixtures/cpp20-sdk-project)
- [x] Generate opt-in CMake and Meson cross files in the installed SDK for
  the pinned static and shared C++20 runtime packages. Audit header and link
  inputs. Both backends ran native static and PIE/DSO builds in QEMU TCG
  with real STL operations, compiler-rt quotient/remainder, exceptions and
  unwind cleanup.
  [Installed SDK project](docs/sdk/cxx-runtime-project.md)
- [ ] Integrate the pinned LLVM tools with the generated SDK cross files for
  `x86_64-dunit` C++ with the complete runtime. Audit include and link search
  paths in both static and dynamic builds.
- [x] Build a pinned, reproducible static PIC `compiler-rt` builtins archive
  over Dunit musl. Explicitly link and run 128-bit quotient and remainder
  helpers from the archive in native static and PIE programs under QEMU TCG.
  [Build and verification](docs/sdk/compiler-rt-builtins.md)
- [x] Bootstrap static LLVM `libunwind`, `libc++abi` and `libc++` over the
  pinned Dunit musl and builtins packages. In QEMU TCG, verify three ordered
  DWARF return PCs across a frameless CFI bridge, C++ exceptions and RAII
  cleanup across application translation units, and a standard library
  vector/string/sort/conversion fixture. These are isolated static tests,
  not a qualified shared runtime or complete standard library.
  [Unwind](docs/sdk/libunwind-bootstrap.md) · [C++ ABI](docs/sdk/libcxxabi-static.md) ·
  [Standard library](docs/sdk/libcxx-bootstrap.md)
- [x] Generate a relocatable opt-in profile in the installed SDK for the
  qualified static LLVM runtime packages. Move SDK, packages and profile
  together, then compile and link an external C++20 program and run STL,
  compiler helpers and exception cleanup in QEMU TCG.
  [Installed static profile](docs/sdk/cxx-runtime-static.md)
- [x] Build pinned shared `libunwind.so.1` and a native PIE/DSO callback
  fixture. In QEMU TCG, verify three indexed modules and three ordered
  DWARF return PCs across a frameless DSO bridge, with explicit SONAME,
  dependencies, RELRO and immediate binding. This fixture does not test
  exception propagation.
  [Shared unwind](docs/sdk/libunwind-shared-bootstrap.md)
- [x] Build shared `libc++abi.so.1` against the verified native shared
  unwinder. In QEMU TCG, exercise a PIE throwing through a DSO, RTTI,
  cleanup and rethrow with an exact ELF dependency closure.
  [Shared C++ ABI](docs/sdk/libcxxabi-shared.md)
- [x] Build pinned shared `libc++.so.1` against the native shared C++ ABI
  and unwinder. A native PIE and user DSO share heap-backed vector/string
  values, sorting and floating-point `charconv` in QEMU TCG with the
  declared dependency closure and native interpreter.
  [Shared standard-library smoke](docs/sdk/libcxx-shared.md)
- [x] Verify two native `dlopen`/`dlsym`/`dlclose` cycles in each of two
  child processes, plugin RTTI and unwinding, and constructor/destructor
  order at process exit in QEMU TCG. Closing a handle does not unload the
  DSO in this musl build.
  [DSO lifecycle smoke](docs/sdk/cxx-dso-lifecycle.md)
- [x] Qualify a static standard-library synchronization fixture in QEMU TCG:
  two `std::thread` workers, condition variable signal/timeout, atomic
  wait/notify and isolated primitive TLS.
  [Threading smoke](docs/sdk/libcxx-threading-smoke.md)
- [x] Qualify nontrivial C++ thread-local destruction with the native musl
  hook and pinned libc++abi forwarding entry. Static and native PIE tests
  with a resident DSO verify main-before-global ordering, ordinary and
  explicit pthread teardown, re-entrant registration, late POSIX key
  callbacks, and abnormal-exit exclusions in QEMU TCG.
  [TLS qualification](docs/verification/native-cxx-tls.md)
- [x] Build an opt-in static `std::filesystem` profile and exercise path,
  status, size, directory iteration, rename/readback and removal of owned
  temporary files in QEMU TCG.
  [Filesystem bootstrap](docs/sdk/libcxx-filesystem.md)
- [x] Exercise static `std::chrono` clocks against native realtime and
  monotonic reads, a monotonic sleep interval, Gregorian leap-day arithmetic
  and negative Unix time in QEMU TCG. This does not qualify time zones or tzdb.
  [Chrono smoke](docs/sdk/libcxx-chrono-smoke.md)
- [x] Verify the pinned core runtime staging: four static LLVM runtime
  archives as installed SDK link inputs, and `libc++.so.1`, `libc++abi.so.1`
  and `libunwind.so.1` under `/system/lib` in the tested full image overlay.
  Verify the native musl interpreter path and the ELF dependency closure.
  The separate shared unwind and ABI fixtures qualify DWARF across a
  PIE/DSO boundary.
  [Core staging](docs/sdk/cxx-runtime-project.md) ·
  [Cross-DSO unwind](docs/sdk/libunwind-shared-bootstrap.md)
- [x] Run a mixed C/C++20 installed-SDK CMake workload on the current musl
  family: static `std::filesystem` with workers, condition variables, atomic
  wait/notify and `std::chrono`; native PIE and a versioned DSO exercise the
  same synchronization and clocks with shared filesystem disabled. Run the
  unchanged stock C loader regression in its own boot on the same Full SDK
  Terminal image. Both QEMU TCG boots passed with exact linked dependencies,
  attributed exit codes and clean VFS handles.
  [Current-pin mixed workload](docs/verification/cxx-runtime-workload.md)
- [x] Qualify the separate opt-in shared `std::filesystem` worker case on
  current musl. A native PIE and versioned DSO used real libc++ filesystem
  functions to create, rename, size, enumerate, read and remove owned
  temporary records. The one-command QEMU TCG boot exited 0 with clean VFS
  handles; the shared core remains filesystem-off by default.
  [Separate shared filesystem case](docs/verification/cxx-runtime-workload.md#separate-shared-filesystem-native-qualification)
- [x] Run the named installed-CMake C++20 workload in static and PIE/DSO
  modes with filesystem-enabled runtime packages, cross-image exception
  and RTTI checks, TLS, workers and native POSIX. The unchanged C loader
  regression passed in a separate QEMU TCG boot of the same historical
  Full SDK Terminal fixture image. The corrected local-static guard
  also passed static and PIE in a distinct fixture image, including a
  same-child `SIGABRT` check. This does not qualify current stock or the
  full SDK.
  [Integrated SDK and guard evidence](docs/verification/cxx-integrated-sdk-evidence.md)
- [ ] Port `compiler-rt` builtins, `libunwind`, `libc++abi` and `libc++` over
  Dunit musl. Verify DWARF unwinding across executable/DSO boundaries and stage
  the required static and shared libraries with declared loader paths.
- [ ] Build a C++20 executable and DSO through the SDK and run them in Dunit
  through `tools/qemu_test.py`. Exercise cross-DSO exceptions, RTTI, constructors
  and destructors, `std::thread`, TLS, mutex/condition variable, atomic wait,
  `std::filesystem`, `std::chrono` and `dlopen`. Verify output and exit status,
  W^X/RELRO and resource reclamation. Run the static variant and existing C
  loader regression alongside it. The named historical-image tests above
  do not qualify the broader SDK or a current stock build. Add individual
  C++23 features as workloads require them.

### P0.3 Missing POSIX Runtime Foundations

- [x] Expose the kernel ChaCha20 CSPRNG to `getrandom`, libc `getentropy`, auxv
  `AT_RANDOM` and `/dev/random`/`/dev/urandom`. The pool mixes processor entropy,
  timing jitter and VirtIO-RNG when available. Physical source qualification
  belongs to the [bare-metal roadmap](DUNIT_OS_BARE_METAL_ROADMAP.md).
  [Entropy implementation](kernel/src/entropy.rs) · [Loader tests](tools/m6_ldso_markers.json)
- [x] Implement signal delivery, masks, alternate stacks, thread targeting,
  supported fault signals and interruption/restart behavior. Implement
  descriptor IPC transfer with ownership constraints and persistent WaitSet
  support for `epoll` including edge/one-shot modes. Keep the signal, descriptor
  transfer and epoll suites in the native CI matrix.
  [CI](.github/workflows/Build.yml)
- [x] Exercise `getrandom`, signal masking and descriptor transfer together
  in an isolated mixed C/C++ SDK transaction, with authenticated native IPC,
  payload equality, EOF and child cleanup. Both bootstrap link modes passed
  in QEMU TCG. Full P0.2 runtime integration remains open.
  [POSIX-chain smoke](docs/sdk/posix-chain-smoke.md)
- [x] Run the integrated native POSIX transaction with the installed static
  C++20 SDK profile and a native PIE using the qualified shared LLVM runtime.
  Check the opaque `getrandom` token, kernel-attributed descriptor and signal
  delivery, CLOEXEC, EOF, libc++ numeric parsing/sorting and child exit. Both
  modes passed QEMU TCG with clean VFS handles.
  [Runtime POSIX smoke](docs/sdk/cxx-runtime-posix.md)
- [ ] Exercise `getrandom`, signals and cross-process descriptor passing in the
  P0.2 runtime integration fixture. Track broader POSIX coverage, including
  process-image `exec`/`fork`, cancellation and socket adaptation, in
  [M6](DUNIT_OS_TECHNICAL_ROADMAP.md#m6--native-static-musl-and-c-toolchain)
  and [M8](DUNIT_OS_TECHNICAL_ROADMAP.md#m8--networking-and-platform-services).

P0 closes when the supported dynamic profile, both C++20 link modes and the
ABI compatibility checks pass from a clean SDK build and pass native QEMU tests.

## P1 — SMP, Scheduler & Core Performance Completion

The OP3 safety matrix, OP4 concurrent dispatch on 1/2/4/8 KVM vCPUs, OP5 loaded
desktop, OP6 input/IPC/frame lifecycle and OP7 software-rendering acceptance are
complete within those workloads. [OP3](docs/performance/op3-verification.md) ·
[OP4](docs/performance/smp.md#op4-verification) ·
[OP5](docs/performance/scheduler-profile.md#loaded-gui-acceptance) ·
[OP6](docs/performance/op6.md) · [OP7](docs/performance/op7.md)

- [x] Record the OP0 reference and OP2 timer/APIC software results for their
  named workloads. [OP0 reference](docs/performance/measurements.md#integrated-op0-and-op9-reference) ·
  [OP2 deadline results](docs/performance/op2.md#7-december-2026-kvm-results).
- [ ] Close the remaining OP8 memory/file/I/O gates using the workloads and
  budgets owned by the [performance roadmap](DUNIT_OS_PERFORMANCE_ROADMAP.md#op8--memory-files-and-io).
- [ ] Publish the OP9 scaling and loaded-desktop results with the agreed budget
  decisions and the correctness and performance regression gates. Record
  physical system results through the
  [bare-metal roadmap](DUNIT_OS_BARE_METAL_ROADMAP.md).

P1 closes with the [OP9 acceptance matrix](DUNIT_OS_PERFORMANCE_ROADMAP.md#op9--final-matrix-and-regression-protection).

## P2 — Installed Disk Root, Demand Paging & Memory Scalability

The installer can write a bootable ESP with an initrd and format a DunitFS system
partition. The default Live profile uses MemFS and a separate `/persist`; the
opt-in Installed Minimal session instead boots with a read-only DunitFS System.
[Installer](kernel/src/storage/installer.rs) ·
[Image writer](tools/install_disk.py) · [VFS](kernel/src/fs/vfs.rs)

- [x] Demand-page read-only file mappings and share physical cache pages across
  processes. Exercise private write isolation, invalidation, mapping splits and
  memory-pressure behavior in the [mmap suite](tools/m6_mmap_cache_markers.json).
- [x] Reclaim empty page tables and unpinned cache pages. Exercise sparse
  anonymous ranges, protection changes and process OOM recovery in the
  [memory-scale suite](tools/m6_scale_oom_markers.json).
- [x] Batch VirtIO-blk scatter/gather I/O and coalesce and prefetch DunitFS
  reads. Throughput, persistence and read-ahead coherence stay in
  [OP8](docs/performance/op8.md).
- [x] Seed native PIE and `ET_EXEC` payloads and two DSOs on an installed AHCI
  volume in SeaBIOS. Boot the same disk under OVMF and compare all four files
  byte for byte. Execute the payloads from `/persist/ldso`, confirm both DSO
  paths and exercise relocations, dynamic TLS and RELRO. The ESP initrd supplies
  MemFS and the interpreter. [Disk loader suite](tools/test_installed_disk_ldso.py)
- [x] Qualify native C PIE and `ET_EXEC` with the interpreter and DSOs read
  from installed read-only System, not from ESP rescue or Data. The opt-in
  Minimal add-on passed BIOS/UEFI × AHCI/VirtIO, including missing-runtime
  behavior and continued use of the static shell. This qualifies C loading,
  not a C++/Rust port or demand paging of the main ELF.
  [Installed-System loader gate](tools/test_installed_system_ldso.py)
- [x] Add an opt-in v3 read-only System table for fresh Installed Minimal
  images. The original software matrix passed three qualified lanes and the
  merged BIOS/AHCI repeat verified two resets and recovery from a torn mirror.
  BIOS/VirtIO remains unqualified; the default is still v2.
  [Image and test scope](docs/installed-minimal-v1-image.md)
- [x] Inventory the stock DWM payload and its installed System requirements
  without changing boot or privileges. The current 32 MiB System cannot fit
  even the measured stock files, regardless of record-table version.
  [Read-only preflight](docs/verification/installed-dwm-preflight.md)
- [x] Qualify opt-in Compact Installed DWM on a fresh Minimal v2/v2 image
  in BIOS/AHCI QEMU TCG. Boot Terminal and Calculator from read-only System
  and exercise real keyboard and pointer input. Deny both seat acquires to
  an ordinary same-path child, verify missing layout enters rescue, and
  retire the seat on post-acquisition configuration failure without switching
  the published root. Live and ordinary Installed choices are unchanged.
  [Compact scope and exact software checks](docs/verification/installed-dwm-compact.md)
- [x] Qualify opt-in 160 MiB read-only System v3 on a fresh 384 MiB
  Installed Minimal image with Data v2. After correcting fresh FAT32 ESP
  formatting, BIOS/AHCI QEMU TCG passed two scenes: disk-backed Terminal
  read exact asset 069 at LBA 366370, and separate explicit Archive Recovery
  preserved System and Data. System defaults are unchanged; other firmware
  and buses, migration, and real hardware remain outside this check.
  [Expanded image and verification scope](docs/installed-minimal-v1-image.md)
- [x] Qualify the same fresh opt-in 384 MiB image with 160 MiB read-only
  System v3 and Data v2 in **UEFI/AHCI QEMU TCG**. The matched historical
  donor passed disk-backed Terminal with Calculator and the late asset, then
  separate explicit Archive Recovery. This is not a current stock rebuild,
  a VirtIO result, or a change to any default.
  [Exact expanded UEFI/AHCI evidence](docs/verification/expanded-system-v3-uefi-ahci.md)
- [x] Qualify the fresh opt-in 384 MiB expanded profile in **UEFI/VirtIO
  QEMU TCG**. The matched historical donor passed both the installed
  read-only Terminal with Calculator and the late asset, and explicit
  Archive Recovery, on the same virtual disk. No stock rebuild, physical
  host, BIOS/VirtIO, migration or default change is implied.
  [Exact expanded UEFI/VirtIO evidence](docs/verification/expanded-system-v3-uefi-virtio.md)
- [ ] Close [M5 installed root](DUNIT_OS_TECHNICAL_ROADMAP.md#m5--installed-root-provisioning-and-recoverable-storage).
  Produce a disk image where `/system/{bin,lib,share,services}` and `/apps/<id>`
  come from DunitFS. Qualify full boot into init and userspace without the ISO or
  full userspace initrd on BIOS/UEFI × AHCI/VirtIO-blk. Keep recovery explicit and
  verify partition identity, durability, restart and read-only behavior with M5.
- [x] Run a native C PIE and DSO with 2 MiB payloads each from the installed
  AHCI volume in two concurrently live processes. Verify both files after
  reboot and repeat with about 264 MiB of resident anonymous pressure. The
  first and second DSO loads reduced free physical memory by 2,113,536 and
  8,192 bytes respectively in both runs. Record RSS at the barrier, memory
  reclamation, boot archive size and pair launch time.
  [Workload](tools/test_installed_disk_pressure.py) ·
  [Measurements](build/roadmap-p2-pressure/run-752eou6f/measurements.json)
- [ ] Extend the disk-backed workload to C++ and Rust once P0.2 is ready.
  Capture peak RSS and compare launch time and boot archive size under memory
  pressure using the P1 measurement contract.

P2 closes when the installed-root matrix and disk-backed workload both pass.

## P3 — GPU & Hardware-Accelerated Display Pipeline

### G0 — Display Backend Trait & Multi-Buffer Scanout

- [x] Keep display ownership in `gui_server` and route presentation through the
  kernel `DisplayBackend` contract. Support bounded shared scanout slots and a
  WaitSet-ready presentation completion descriptor. The descriptor reports
  completion at the display backend. [Display ABI](abi/README.md)

### G1 — `VirtIO-GPU` 2D Driver & Zero-Copy DMA Scanout

- [x] Initialize VirtIO-GPU `controlq` and `cursorq` in QEMU `virtio-vga`.
  Support damage-scoped `TRANSFER_TO_HOST_2D`/`RESOURCE_FLUSH` and attach pinned
  guest pages directly to remove the guest staging copy. Retire pages after
  fenced resource release or confirmed reset, including slot eviction and
  reattachment. Exercise shared present, retirement and cursor commands in the
  [scanout suite](tools/gpu_scanout_markers.json).

### G2 — Compositor & `gui-v1` Direct-Scanout / Damage Fast Path

- [x] Implement explicit dirty rectangles and bounded client buffer lifecycles.
  Promote an opaque fullscreen client with compatible geometry and pixel format
  to shared scanout where eligible. Composite overlays, transitions and
  translucency through the software `dunit-render`/SSE2 path. Keep Bochs VBE
  and the Limine framebuffer for fallback.
  [Frame lifecycle](docs/performance/op6.md#frame-backpressure-and-resize) ·
  [Compositor path](userspace/system_apps/gui_server/src/gpu_scanout.rs)
- [x] Compare eight exact 1920×1080 frames outside the fixed cursor masks on
  Bochs and VirtIO-GPU in a private QEMU TCG DWM scene. Check promotion and
  overlay/restore paths, zero compositor repaint or present during 21 cursor
  updates, and exit/reap of the same client with no clients left.
  [Native scene](docs/performance/g2-qemu-host-trace.md#22-december-2026-native-capture)
- [x] Separately account for the compositor's legacy scratch copies, payload
  requested and payload from accepted calls. Bracket QEMU host command
  dispatch between successful capture anchors. The observed desktop scroll
  used a replacement backing; QEMU dispatch is not a completion or byte count.
  [Guest reports](docs/performance/scanout-present-timing.md) ·
  [Native trace](docs/performance/g2-qemu-host-trace.md#22-december-2026-native-capture)
- [x] In a separate low-level VirtIO-GPU 2D boot, verify a changed-pixel
  same-active-backing partial flush and unchanged pixels outside the rectangle,
  without a new scanout selection. Retain the last-reader retirement probe.
  [Low-level verification](docs/performance/gpu-same-backing.md#22-december-2026-native-capture)
- [ ] Qualify changed-pixel retained-direct backing in the DWM scene. Measure
  total guest copies, host transfer volume and completion separately; neither
  guest call elapsed time nor a QEMU flush rectangle establishes those measures.

P3 2D acceptance closes with the compositor matrix. Physical framebuffer and
GPU qualification belongs to the [bare-metal roadmap](DUNIT_OS_BARE_METAL_ROADMAP.md).

### G3 — 3D / GPU Command Submission Boundary *(Post-G2 / Optional)*

- [x] Qualify a narrow fixed VirGL shader transport on QEMU with a software
  host renderer, using active-display-lease-gated synchronous private images,
  actual 3D command fences and readback verification. The optional WM
  experiment applies it only to a supported complete small card; larger
  surfaces, ordinary unsupported hardware and default builds remain CPU.
  [Experimental G3 ABI and measurements](docs/architecture/g3-shader-prototype.md).
  This does not qualify a persistent compositor resource ABI, direct GPU scanout,
  hardware acceleration or 60-Hz desktop throughput.


- [ ] Use OP9 results to identify a rendering workload that needs a separate 3D
  path. Once G2, P0 and P1 are stable, evaluate VirGL or Venus in QEMU, or
  evaluate a native driver on an explicitly supported device.
- [ ] Agree on the command and fence ownership contract before adding a 3D
  interface. Qualify a capability-isolated userspace GPU service with bounded
  command validation, device loss/reset recovery and DMA lifetime checks.
  Unprivileged clients use the service to submit work.

## P4 — Supporting Rich-Application Platform Services

- [x] Add an opt-in bounded font catalog and ordered complete-grapheme
  fallback for single-line canvases. Verify native font loading, fallback
  pixels and matching caret/selection stops in QEMU TCG.
  [Font catalog](docs/sdk/font-catalog.md)
- [x] Add opt-in wrapping to ordered whole-grapheme font fallback. Verify
  visual rows, mixed-font pixels and caret affinities at line boundaries in
  the native QEMU TCG fixture. This does not qualify shaping or bidi.
  [Native verification](docs/verification/p4-native-services.md)
- [x] Qualify the standalone opt-in Latin/Arabic line shaping kit against the
  stock face: Arabic OpenType glyph/mark pixels, a ligature cluster, mixed
  bidi digits, two caret affinities and bounded input rejection in QEMU TCG.
  [Native verification](docs/verification/p4-text-shaping.md)
- [x] Qualify opt-in Latin/Arabic wrapped shaping with stock faces in QEMU TCG:
  bidi row ordering, caret affinities, disjoint selection, whole ligature
  boundaries, whole-paragraph font fallback and bounded rejection.
  [Native verification](docs/verification/p4-wrapped-text-shaping.md)
- [x] Qualify opt-in font lookup in one explicit read-only directory
  capability in a QEMU TCG DWM scene: deterministic face/alias selection,
  exact cmap coverage and a monochrome glyph, denial without READ authority,
  and transfer cleanup. [Native verification](docs/verification/p4-font-lookup-capability.md)
- [ ] **Text shaping and font discovery.** Define the SDK font catalog and a
  portable lookup adapter. Run fixed Arabic or Indic, bidirectional and emoji
  samples through shaping, font fallback, wrapping and selection. Verify
  deterministic glyph positions and that cursor movement and selection follow
  cluster boundaries. [SDK scope](DUNIT_OS_TECHNICAL_ROADMAP.md#images-release-and-remaining-engineering-work)
- [x] Mix two local files into one exclusive PCM output with opt-in `play --mix`.
  Verify the clipped overlap and unchanged longer tail against the exact
  default virtual HDA waveform in QEMU TCG. Multi-client mixing is separate.
  [Native verification](docs/verification/p4-native-services.md)
- [ ] **Audio service.** Build on the
  [exclusive PCM output](docs/architecture/audio.md#pcm-device) and scope the
  capabilities for a userspace mixer. Verify two bounded streams,
  correct mixing with a recorded waveform, underrun recovery, denial without
  authority and cleanup after client or device failure.
- [x] Preserve the original save candidate while an overwrite prompt is
  active; reject queued picker actions until the prompt is resolved. Verify
  the native C++ chooser's Save/Replace path and exact dialog pixels in
  QEMU TCG with disposable input whose bytes remain unchanged.
  [File dialog](docs/sdk/widgets.md)
- [x] Qualify an opt-in native Rust and C++ clipboard round trip for
  `text/uri-list` and an explicit READ|TRANSFER file capability in QEMU TCG.
  Verify exact URI bytes, original inode contents after path replacement,
  cancellation, denial and final handle/clipboard cleanup.
  [Native verification](docs/verification/p4-typed-files.md)
- [ ] **Rich clipboard and file dialogs.** Build a porting adapter over the SDK's
  existing UTF-8, URI, RGBA, custom MIME and scoped file-capability transfers
  and native Open/Save/Directory picker. Select the first standardized formats
  needed by a port and test round trips between native and C++ apps, mediation
  of file access, cancel and revoke. [Transfer contract](docs/sdk/desktop-transfers.md#clipboard-and-dragdrop) ·
  [File dialog](docs/sdk/widgets.md)
- [x] Resolve one native PIE fault and one native DSO fault against their exact
  executable build IDs, then run a stock program with its expected exit status
  and clean VFS handles in QEMU TCG. This is a bounded offline witness.
  [Build-ID fixture](docs/sdk/native-crash-buildid.md)
- [ ] **Developer diagnostics.** In the
  [release engineering track](DUNIT_OS_TECHNICAL_ROADMAP.md#images-release-and-remaining-engineering-work),
  retain a bounded reproducible crash record that resolves against build IDs for
  the executable and DSO. Qualify symbolicated user backtraces through P0.2
  unwinding, persistent logs through P2, and a GDB stub for controlled debug images.

Each service closes with a native I/O or interaction test, a failure and recovery
case, and a denial case where the service mediates authority. Application and
browser-engine selection remain in [M9/M10](DUNIT_OS_TECHNICAL_ROADMAP.md#m9--useful-sdk-applications).

## Recommended Execution Sequence

| Work now | Runs alongside | Integration gate |
| --- | --- | --- |
| P0.1 release compatibility and P0.2 SDK bootstrap | P2/M5 disk-root bring-up | Run the dynamic C loader suite with a DunitFS-backed root, then the C++20 workload |
| P1 remaining OP stages and P3 2D desktop qualification | P0/P2 integration | Measure the same desktop workload through both display paths with OP9 definitions |
| P4 service contracts and host tests | P0/P1/P2/P3 | Qualify each service after its runtime, device or storage dependencies are ready |
| Bare-metal qualification | QEMU regression and performance work | Publish support for each physical configuration after its named gates pass |

Use `tools/qemu_test.py` for guest verification. Retain the image and source
identity, marker contract, full serial log and any required pixel, memory or
performance measurements. Keep benchmark acceptance with the OP roadmap and
physical-device acceptance with the bare-metal roadmap.
