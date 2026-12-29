# DunitOS master roadmap: a native workstation and server platform

Updated 29 December 2026. **Planning document, not a feature-completion claim.**
This is the multi-month execution plan for the original DunitOS repository. Its
goal is a dependable everyday desktop and useful native server OS on x86_64 and
AArch64, with a coherent Dunit SDK, portable applications, a bounded driver
framework, and a sustainable package ecosystem.

## 1. Decision and scope

Dunit will remain its own OS, ABI, SDK and resource model. Unix/POSIX source
compatibility, Linux application compatibility and industry-standard graphics
APIs are valuable compatibility layers, not a reason to turn the native kernel
into Linux. A developer should be able to ship one application package with
architecture-specific native code and common assets. One ISO may contain both
boot targets; one machine-code executable cannot natively execute on two
different instruction sets. Keep Windows Manager policy configurable via Lua;
do not impose a native tiling policy.

The older roadmaps remain the detailed acceptance contracts. This document
consolidates their ordering and adds the work required for real desktop/server
use, not a second set of competing completion checkboxes. An existing item
is closed only by its actual acceptance evidence, never by inclusion here.
See the [complete pinned open-item index](docs/roadmaps/master-open-items.md)
for all 151 literal unchecked checklist items in the original OS roadmaps.
Non-checkbox milestones and adjacent package plans are mapped below too.

Current observation scope (29 Dec): native x86_64 and ARM bootstrap have
recorded QEMU evidence; ARM desktop/drivers and physical machine support are
not established by it. Dunit has native SDK GUI, a musl fork, scoped filesystem
and network contracts, TinyCC/Lua and a dynamic x86 musl loader with fixture
coverage. Qt and several native dependency libraries have narrow x86_64
qualification. WPE WebKit is **in progress**, not a working native browser yet:
Wing's new SDK content-surface adapter is separate from the current host bridge,
the actual JavaScriptCore-only interpreter is being compiled, and scoped TLS
fixtures passed. A usable native Clang, rustc/Cargo, full GTK and public HTTPS
browser page loads are still open. Do not equate any source tree, build archive,
or VM fixture with a released or physically supported product.

## 2. Derive the new plan from the current plans

| Original contract / backlog | Owner in this plan |
| --- | --- |
| [Technical M0–M1, kernel and ABI](DUNIT_OS_TECHNICAL_ROADMAP.md#m0--truthful-baseline-and-executable-contracts) | R0, R1, R3 |
| [Technical M2–M4 GUI protocol, compositor and configurable DWM](DUNIT_OS_TECHNICAL_ROADMAP.md#m2--gui-protocol-and-headless-reference-models) | R0, R4, R8 |
| [Technical M5 installed root](DUNIT_OS_TECHNICAL_ROADMAP.md#m5--installed-root-provisioning-and-recoverable-storage) | R1, R2, R10 |
| [Technical M6–M7 musl, C and native SDK](DUNIT_OS_TECHNICAL_ROADMAP.md#m6--native-static-musl-and-c-toolchain) | R1, R5, R8 |
| [Technical M8, N0–N7, managed Wi-Fi, service packages](DUNIT_OS_TECHNICAL_ROADMAP.md#m8--networking-and-platform-services) | R3, R7, R10 |
| [Technical M9–M10 applications and browser](DUNIT_OS_TECHNICAL_ROADMAP.md#m9--useful-sdk-applications) | R6, R8 |
| [Technical images and release gates](DUNIT_OS_TECHNICAL_ROADMAP.md#images-release-and-remaining-engineering-work) | R0, R2, R12 |
| [Platform P0, native package portability](DUNIT_OS_PLATFORM_ROADMAP.md) | R1, R5, R6 |
| Platform P1–P2, performance and installed disk | R1, R2, R12 |
| Platform P3 G0–G3 and retained direct scanout | R4 |
| Platform P4 font, shaping and platform services | R6, R8 |
| [Performance OP0–OP9](DUNIT_OS_PERFORMANCE_ROADMAP.md) | R0, R1, R4, R12; preserve completed measurements, finish every outstanding budget/physical qualification |
| [Bare-metal BM0–BM7 and wireless](DUNIT_OS_BARE_METAL_ROADMAP.md) | R0, R2, R3, R4, R7, R12 |
| [Network-first engineering](docs/network/network-first-roadmap.md) | R3, R7, R10 |
| [Defensive assurance programme](docs/architecture/defensive-assurance.md) | R0, R3, R10, R12 |
| [Dunit-PB PBC milestones 1–6](https://github.com/DunitOS/Dunit-PB/blob/main/PBC-ROADMAP.md) | R6 |
| [Dunit-PB port queue](https://github.com/DunitOS/Dunit-PB/blob/main/BACKLOG.md) | R5–R10, ordered by dependencies |
| [Native Qt next gates](https://github.com/DunitOS/Dunit-PB/blob/main/QT-PORT-STATUS.md#next-gates) | R1, R4, R6, R8 |

No original open milestone may vanish from this crosswalk. The source index
pins the exact original wording before this revision. When a source roadmap
changes, reconcile the index and master ownership; keep checked boxes and
historical receipts intact.

## 3. Sequence and release gates

The following are dependency gates, not promised calendar deadlines. Over a
multi-month programme, independent library builds and documentation can run
in parallel, but public contracts, shared images and main-branch integration
have a single owner at a time.

| Phase | Deliverable | Gate |
| --- | --- | --- |
| A / current | Native browser foundations and developer toolchain | R0, selected R1/R5/R6, actual HTML+JS+HTTPS page in Dunit; continue the already approved work |
| B | Daily-driver installation on a named reference PC | R1–R3, R7, R8 and BM reference receipts |
| C | Hardware accelerated desktop and standard graphics APIs | R4; first VirtIO then named physical GPU, safe fallback |
| D | Native application ecosystem | R5–R6, R8–R9; PBC transactions plus real apps |
| E | Stable server edition | R2, R3, R7, R10; unattended restart, remote admin and backups |
| F | Container/VM compatibility and broader hardware | R11, additional R4/R7; no Linux compatibility claim without evidence |
| Continuous | Performance, physical matrix and release lifecycle | R0, R12; measured regressions and recovery |

Do not wait for every language or GPU vendor before shipping a narrow tested
edition. Do not postpone the core installation and recovery gates indefinitely
to collect package counts.

## R0 — Contracts, evidence, maintainability and release discipline

- Keep the existing native architecture and contributor boundaries. Extend
  public syscalls, GUI/network/resource rights, persistent formats, or system
  policy only after the required reviewed design and explicit owner decision.
- Record kernel, SDK, target, toolchain, exact dependencies, ISO/disk identifiers,
  test inputs, native exit and clean resource ownership. Distinguish host model,
  cross-compiled object, native QEMU execution, physical test and release.
- Keep CI warnings and regression gates, explicit unsupported operations,
  pinned upstream revisions and reproducible recipes. Do not stub success,
  weaken checks, silently enable privileges or use foreign host libraries.
- Retain small fast smoke tests and periodic long normal workloads; use the
  supported QEMU harness. Store receipts beside the source. Keep a named
  hardware compatibility matrix rather than marketing claims of universality.
- Publish coherent tested main commits. Make new features optional until the
  intended scope is qualified. Track failure/rollback paths and unfinished
  gates as first-class evidence.

**Exit:** each shipped feature is traceable to a versioned contract, acceptance
receipt, relevant target scope, and recoverable unsupported behavior.

## R1 — Kernel, memory, process and native runtime readiness

- Preserve Rust-owned cross-architecture HAL and same source kernel. Close
  architecture-specific interrupt, timer, MMU, TLS, physical device, SMP and
  scheduler parity separately on x86_64 and AArch64. Architecture-specific
  instructions belong behind the HAL, not in application code.
- Close remaining M1/OP gates: scheduler fairness, accounting, CPU affinity
  where justified, wait-set/IPC wake latency, thread and process lifecycle,
  clean reaping, stable time and realistic parallel workloads.
- Make large native application support a reviewed budgeted design: file-backed
  demand paging, disk-backed ELF/DSO loading, mapping accounting, ordinary
  large libraries and datasets, permission checks, OOM recovery, bounded
  resource lifetimes and unload. Current 16 MiB profile limits are not to be
  silently bypassed or raised; review and measure new contracts if required.
- Finish native musl and dynamic ABI qualification, installed loader/DSOs,
  TLS/relocations, shared C++ runtime, stable libc/SDK compatibility and
  comprehensive resource ownership. Fill actual POSIX gaps needed by real
  applications; do not synthesize Unix identities or claim Linux syscalls
  where Dunit native semantics differ.
- Standardize x86_64/AArch64 build manifests, shared assets and loader
  selection; actual executables and dependency graphs are target-specific.
  Keep default W^X, guard pages, protected kernel memory and fail-closed
  trust/entropy semantics.

**Exit:** native C/C++ and Rust multi-process, multi-thread workload with shared
libraries and persistent files runs under ordinary and memory-pressure
conditions, with measured limits and recovery, on each claimed target.

## R2 — Installed system, storage, updates and recovery

- Finish M5/P2/BM3: reliable installer, partition discovery (GPT/UEFI),
  installed root, data volumes, boot recovery and safe provisioning.
- Qualify DunitFS filesystem features and metadata on real workloads, free
  space accounting, atomic publication, synchronization, crash recovery,
  remount, read-only repair and migration. Decide persistent user/group/ACL
  semantics explicitly before offering multi-user services.
- Separate system, package, configuration and personal data. Add a verified
  update staging/activation path with rollback and preserved user data;
  do not rely on initrd for a normal installed workstation.
- Expand storage support: AHCI, NVMe, modern VirtIO-blk, USB mass storage,
  Intel VMD as actual demand warrants. Prioritize ext4/FAT read or interchange
  compatibility and exFAT only if licensing/implementation and test scope fit;
  avoid multiple new writable filesystems until DunitFS is robust.
- Add backup/restore and offline rescue tooling, installer logs, capacity
  diagnostics, update interruption and full disk handling. Optional encryption
  and secure boot require a specified key/recovery model rather than a default
  promise.

**Exit:** install to a named disk, reboot into normal root, install/update a
package, survive a controlled interrupted transaction and recover without
losing unchanged personal files.

## R3 — Security, reliable isolation and operational defaults

- Keep kernel-owned DMA and device arbitration, process-isolated address spaces,
  scoped resource handles, least authority, explicit transfer and revocation.
  Do not equate POSIX compatibility with authority.
- Design user/session/service principals, administrator authorization and
  permission checks with actual storage ownership. Make service and app
  permissions inspectable; privilege is explicit rather than ambient.
- Preserve trusted entropy, authenticated TLS, verified package sources,
  signatures/digests, revocation/update and verified origin. Do not offer
  permissive default certificate verification just to make a site work.
- Build a separation model for browser web/network processes, packages,
  untrusted content, storage and device access. Add memory/resource limits,
  controlled service restart, audit logging for administrative operations,
  dependency inventory, signed releases and rollback.
- Retain the existing assurance plan; security is an ongoing engineering
  property, never a promise of immunity. Use ordinary authorized functional
  checks and controlled fixtures for policy/cleanup/recovery.

**Exit:** documented and reviewed permission model, ordinary permitted and
refused operations give predictable results, resource budgets are respected,
and restart/recovery and updates preserve the intended ownership boundary.

## R4 — Graphics, common GPU platform and physical drivers

### R4.0 Design: one platform contract, family backends, no giant monolith

The goal is one stable **Dunit GPU/Display abstraction** for the SDK and DWM,
implemented by a lightweight common driver framework and vendor-family
packages. A single installable Intel, AMD or NVIDIA package may select the
correct generation module using a verified PCI ID and capability table.
This is not one binary/register sequence for every GPU. Modern integrated
and discrete GPUs have different firmware and memory models; older hardware
must be explicitly unsupported or receive its own qualified backend.

Proposed division (architecture decision to be reviewed before modifying ABI):

- Kernel: device discovery and ownership, bus/IOMMU and interrupt integration,
  protected mapping and bounded DMA lifetimes, resource accounting, reset and
  recovery primitives. Preserve exclusive display/input ownership.
- Driver component/service: device-specific initialization, display modes,
  memory/queue routing, completion, power and fault recovery, capability
  queries and generation-specific firmware handling.
- Userspace graphics driver: shader compiler, pipeline/cache/resource
  management and standard graphics frontends; reuse suitable Mesa components.
- SDK/DWM: one presentation and buffer API, damage, color/scale, multiple
  monitors and synchronized presentation; no special-case application
  rendering for a particular vendor. Preserve CPU fallback.

No Linux kernel module is directly loadable by Dunit today. Reuse algorithms,
register definitions, device tables and userspace libraries from clearly
identified upstream sources where their licenses permit. Inventory their Linux
dependencies and firmware requirements; adapt only explicit needed interfaces.
Choose a narrow portability boundary in the native driver service, not a
general Linux kernel shim by default. Keep original copyright/license notices,
review license compatibility and redistribution terms before importing code or
firmware. Do not pretend that open kernel source implies all firmware and
userspace components are open.

### R4.1 Complete G0–G3 before expanding hardware

- Keep VirtIO-GPU 2D/fences/damage/direct scanout and CPU framebuffer fallback.
  Close P3 retained-direct changed-pixel coverage and all OP measurement gates.
- First qualify ordinary accelerated software/virtual graphics workloads,
  then evaluate VirGL or Venus according to existing P3. Do not call a host
  renderer acceleration on physical hardware.
- Define reviewed resource/queue/completion, memory ownership, isolation and
  recovery contracts before general GPU submission. Qualify loss/restart,
  ordinary frame completion, resize and cleanup with exact pixel evidence.
- Add genuine monitor discovery, mode selection, hotplug, scaling, refresh,
  multi-monitor, cursor and color management, with fallback on unsupported
  connectors. Measure 1080p and 4K desktop frame time and memory/copies
  separately from throughput on real GPU hardware.

### R4.2 Hardware family plan (initial proposed families; exact devices TBD)

| Family package | Reuse/reference | First realistic qualification target | Scope notes |
| --- | --- | --- | --- |
| VirtIO / firmware fallback | Existing Dunit 2D and G3; VirGL/Venus, Mesa software references | QEMU x86_64 and ARM as supported | VM graphics, not physical GPU proof |
| Intel integrated | Linux [i915](https://docs.kernel.org/gpu/i915.html), [Xe](https://docs.kernel.org/gpu/xe/), Mesa [ANV](https://docs.mesa3d.org/drivers/anv.html) / Iris | one available, named recent Intel iGPU (prefer a documented modern generation) | package dispatches supported generations; shared display code is useful, not identical GPU engines; firmware/UMA support is explicit |
| AMD integrated + discrete | Linux [amdgpu](https://docs.kernel.org/gpu/amdgpu/index.html), Mesa [RADV](https://docs.mesa3d.org/drivers/radv.html) / RadeonSI | one named RDNA-family APU and independently one named discrete GPU | common AMD driver family, separate memory placement, display/firmware and IP-generation profiles; legacy Radeon deferred |
| NVIDIA | Nouveau + Mesa [NVK](https://docs.mesa3d.org/drivers/nvk.html); study [official open kernel modules](https://github.com/NVIDIA/open-gpu-kernel-modules) | one named modern supported Turing-or-newer GPU, then another generation | open NVIDIA modules are Linux-oriented and rely on matching GSP firmware/userspace; cannot promise every GeForce or an entirely open firmware stack. Prefer open userspace path where feasible. |
| ARM SoC GPUs | Mesa vendor-specific drivers (Panfrost/PanVK, Freedreno/Turnip, V3D where applicable), actual upstream hardware references | one named AArch64 reference board and its display controller | ARM CPU support is not GPU support; SoC families require distinct drivers |
| Other/legacy | firmware framebuffer, later specific backends | only when there is a concrete user and device | no automatic universal GPU claim |

For each hardware family: select PCI/device/firmware and generation; verify
display-only first; then acceleration/resource/completion; then resume/reset;
then multi-monitor and standard APIs. Test on physically available equipment.
Keep one backend per family in packaging, small generation modules and a
shared reusable core. Publish tested device IDs, driver capabilities, firmware
requirements, unsupported features and observed limitations.

### R4.3 Standard graphics API strategy

- Do not invent a full competing shader language and renderer. Port the
  required Mesa infrastructure and platform winsys/loader glue in increments.
- First software reference (where feasible) to exercise APIs and native
  surface integration, then standard Vulkan loader/ICD path, chosen physical
  driver and native window-system integration. Version and claim only the
  features actually passed. Vulkan conformance requires its own test programme.
- OpenGL ES/EGL and desktop GL as required by Qt/GTK/WPE and games; consider
  Mesa Zink for GL on a qualified Vulkan backend instead of duplicated
  hardware render paths. Do not advertise WebGL just because a GPU can clear
  pixels. Enable it after WebKit's actual graphics context and surfaces work.
- Hardware media decode/encode and compute are distinct later capabilities.
  Keep CPU rendering / software codecs usable on unsupported devices.

**Exit:** a physically tested display/graphics path on a named Intel and AMD
reference device, followed by NVIDIA in its documented support scope; real
SDK/DWM acceleration, stable frame ownership, resize/hotplug/reset recovery,
and standard API workloads with published measured results. Extend the matrix
one device generation at a time.

## R5 — Languages, compilers and developer workstation

Complete the already approved native Clang + LLD/C++20/23 and Rustc/Cargo
work before widening the stack. Provide reproducible host cross-builds as
bootstrap, then prove a compiler runs *inside* Dunit and outputs a new native
program that runs in Dunit. Distinguish compiler libraries from working drivers,
language runtime support from complete language ecosystems, and static from
dynamic SDK profiles.

| Priority | Candidate | Native acceptance (not just cross-built) |
| --- | --- | --- |
| 0 | Existing C, Lua, shell; Clang/LLD and libc++ C++20/23 | compile/link/run C and C++ projects with threads, file I/O, exceptions and shared-library scope documented; retain TinyCC/Lua |
| 1 | Rust std, rustc and Cargo | actual native toolchain, offline project build/test, dependency resolution, target std, proc macros, reproducible native artifacts |
| 2 | Python / CPython, then pip & venv | interpreter, stdlib, native extension build/import, file/threads/network with supported policy; offline package wheels before real indexes |
| 3 | JavaScriptCore interpreter | actual C API, JavaScript semantics and native command-line runtime if useful, WPE integration; JIT/Wasm separate, opt-in and reviewed |
| 4 | Go | runtime scheduler, threads/futex/GC, file/network, native build of a small service; no Linux syscall impersonation |
| 5 | Java / OpenJDK | first interpreter/VM and standard library, then javac, GC/thread/file/network, native JVM runtime; JIT and desktop/AWT only after separate prerequisites |
| Later | Ruby, Perl or other portable interpreters, build tools | prioritize real user demand and reuse already qualified dependencies |

.NET is not a current priority. Avoid adding several language runtimes before
the basic build ecosystem (make, CMake, Ninja, pkg-config, assembler/linker,
Git, curl, archive tools, debugger and diagnostics) is actually usable.
Plan LLVM cross targets and architecture-specific runtime libraries coherently;
do not force cross-GPU/architecture features into an app's first native port.

**Exit:** developer can install supported toolchain packages, build a small
project and one representative real project from source entirely inside Dunit,
run/debug it, and produce both architecture artifacts through SDK automation
where the target is qualified.

## R6 — Dunit-PB, PBC and software distribution

Close all six PBC milestones, not just repository population.

- Version recipes: source digest/commit, patch order, dependencies by target,
  declared artifacts, license, English keywords, build environment, validated
  host/target split and qualification scope.
- Multi-source package index (user-configurable Git sources), deterministic
  resolution/origin/target/ABI lock, offline metadata search, explicit trust
  and version conflict selection. Search never executes a recipe.
- Native verified Git/HTTPS transport, cache, source verification, isolated
  builders. A downloaded recipe cannot grant itself elevated filesystem,
  network or device authority. Privileged activation is separate from build.
- Support native x86 and AArch64 outputs, shared resources, strip only safe
  debug artifacts, deduplicate identical common data, record installed file
  ownership, architecture and ABI. Do not install a staging-only archive
  beyond the guest's current file limits.
- Atomic install/upgrade/delete and rollback, package dependencies/deletion
  protection. Preserve user data and settings. Commands: `pbc -i`,
  `pbc -u`, `pbc -d`, `pbc -s` as specified in the existing PBC plan.
- Build useful foundations (archive, compression, XML/JSON, Unicode, TLS,
  SQLite, fonts, image/video/audio libs); then native Qt/GTK applications;
  grow the backlog by need, not inflated package counts. Add a graphical
  package UI via Dunit SDK only after CLI transactions are sound.

**Exit:** install two real applications with dependencies from multiple
sources, run them after reboot offline, update and remove without orphaning
shared dependencies, and recover an interrupted update.

## R7 — Physical I/O, network, power and peripherals

- Wired: finish N0–N7 ordinary TCP/UDP/DNS/DHCP/IPv6/multiple interface
  operation, link loss/recovery, supervised service restart, throughput and
  resource accounting; qualify actual Intel/Realtek NIC and VirtIO-net profiles.
  Expose network configuration, diagnostics and policy errors through approved
  contracts. Outbound browser network service and default certificate trust
  remain separate gates from private TLS fixtures.
- Wi-Fi: prioritize a named Intel adapter first, then a second actual chipset
  family (e.g. Realtek or MediaTek) based on availability; firmware,
  scanning/association, ordinary disconnect/rejoin and configurable network
  UI; modern security standards only with proper complete implementation.
  Bluetooth follows a versioned controller/host stack and ordinary pairing.
- USB: xHCI and real HID keyboards/mice first, then USB storage, hubs and
  hotplug, audio devices and printers. USB controller support is not all
  USB devices; enumerate supported classes.
- Input: keyboard layouts, composed text/IME, touchpad gestures and scrolling,
  precision pointer, multiple displays/seats as real use requires, accessibility.
- Audio: Intel HDA and one real codec path, mixer/device discovery,
  per-application playback and capture authorization, USB audio later.
  FFmpeg/media tools do not establish device audio/video support.
- Power/thermal: ACPI/firmware tables, battery, charging, power button,
  brightness, thermal sensing and safe fan/power policy, suspend/resume and
  wake. Add laptop validation without assuming firmware behavior.
- Time/RTC, USB boot and modern storage, serial logs, display and controller
  fallback. Dunit direct hardware coverage must include one repeatable PC,
  then additional laptops and an ARM board.

**Exit:** a named reference laptop or desktop boots and installs, uses real
keyboard/pointer, display, sound, wired networking and storage; wireless,
battery and suspend may be listed separately until actually verified.

## R8 — Desktop platform, SDK, GUI frameworks and browser

- Keep system applications and DWM components on Dunit SDK with a coherent
  design language, themes, Liquid Glass, native text/layout and accessibility.
  Third-party developers can choose Dunit SDK, Qt, GTK, egui or other qualified
  frameworks. Do not require rewriting all apps to use native widgets.
- Close M2–M4, M7/P4 and Qt next gates: native input/IME, fonts/shaping/bidi,
  clipboard/DnD, resize/focus, popup/multi-surface, multi-display/DPI,
  session persistence, dialogs, file managers, settings, notifications,
  launcher/dock/tray, lock and power UI. Preserve Lua configuration and
  complete style catalogs, no hardcoded theme-specific buttons.
- Qt: finish installed/export SDK, required modules and ordinary application
  modes; Qt Quick/RHI, QProcess, media, printing and network/dynamic plugins
  have explicit separate criteria. GTK: finish native GDK/GSK/widgets,
  theme integration and real upstream application testing. Cross target
  parity follows actual builds and guest receipts.
- Wing: native SDK owns the whole browser shell, WPEWebKit owns only page
  content. The native content-surface adapter must preserve the frame owner,
  resize, DPI and events, not launch a second desktop session. Complete
  actual JSC, WebCore/Skia rendering, multiprocess lifecycle, storage, DNS,
  HTTPS and approved browser network service. Native HTML/CSS/JS fixture
  and an ordinary public page (no privileged access) first; then complex
  sites and browser profiles, download handling, tabs, navigation, history,
  WebKit-rendered internal settings, storage, media, GPU/WebGL and isolation.
  Host bridge stays development-only until actual native WebKit replaces it.
- Security, crash recovery, offline mode, usable settings and keyboard
  accessibility count before cosmetic breadth. Compare appearance and
  frame time separately from toolkit feature coverage.

**Exit:** an everyday desktop session with working files, settings,
terminal, editor, notifications and native Wing browsing; real Qt and GTK
applications integrate smoothly and correctly report unsupported features.

## R9 — Useful workstation software and interoperability

Prioritize packages that make Dunit usable rather than chasing arbitrary
counts: shell/coreutils, editors (including a native text editor), terminal,
Git/Curl/OpenSSH client, archivers, search, jq, SQLite, network diagnostics,
media viewers/tools, audio mixer, PDF/printing, screenshot utility,
calculator, fonts, file manager, simple image editor; then office and
development applications (Qt/GTK, e.g. genuine editor/image apps first).
Add office formats, multilingual text, printing and removable storage.
Provide compatibility interfaces for library and CLI apps with explicit
behavior/limits. Linux binary compatibility is not guaranteed by musl source
portability; design separate compatibility or a virtualized environment if
demand justifies it. Each application needs a real reproducible workflow
beyond startup (open/edit/save, rendering, networking or actual useful work).

## R10 — Server edition: a small dependable headless system

- Separate Minimal/Server image and GUI workstation profile. Headless boot,
  installed disk, serial and remote administrative console, native init
  supervision, explicit service units/dependencies, restart policy and logs,
  predictable time, resource quotas, config state and backups.
- Stable multi-user service principals and filesystem ownership; explicit
  administration authentication, scoped network listeners and outbound policy.
  Keep security defaults conservative and verify release/update procedures.
- Network acceptance: long normal TCP/UDP/DNS transfers, IPv4/IPv6,
  links/recovery, local service TLS and real network placement under approved
  scope, throughput/latency and resource counts; repeat on supported physical
  NICs. No security scanner or exploitation requirement.
- First native server packages: OpenSSH server or equivalent reviewed secure
  remote service, HTTP server (e.g. nginx or Caddy once dependencies fit),
  SQLite and then a server database such as PostgreSQL, DNS caching service,
  file transfer/backup, compression tools and supervision. Native packages
  must demonstrate actual serving/administration and orderly shutdown, not
  only compilation. Add monitoring, structured logs, metrics and rotated
  storage. Document one-node use before clusters.
- Deliver package/system update transactions on a running service: controlled
  restart, rollback, persistence and recovery. Storage reliability and stable
  network behavior outrank peak benchmark numbers.

**Exit:** named installed headless machine boots unattended, is manageable
remotely through an approved service, serves a normal HTTP/TLS workload and
database durably, survives service restart/reboot, and updates/rolls back
without losing unchanged data. Publish performance and operational limits.

## R11 — Containers, OCI ecosystem and virtualization (later)

Docker is a product and ecosystem, not a compiler flag. Linux Docker/OCI
images normally contain Linux userspace and expect Linux kernel features;
Dunit's native ABI cannot run them just because it has musl. Do not add a
generic privileged syscall shim or bypass Dunit's resource model. Decide
which bounded compatibility direction is justified:

1. Native Dunit isolated application/service packages with OCI-compatible
   image metadata where appropriate. Define filesystem root views, scoped
   process/principal resources, network/storage policy, quotas, controlled
   image unpacking and service lifecycle; require reviewed contracts.
2. Native OCI-like tooling: fetch/verify an image from an authorized registry,
   build from pinned inputs, cache layers, instantiate a Dunit-native service
   from an isolated root, manage logging/volumes/export/stop/remove. Establish
   native container semantics and recovery; no Linux image claim.
3. For existing Linux containers evaluate a genuinely supported Linux ABI
   compatibility environment or an isolated VM running Linux; choose based
   on complexity, isolation, performance and long-term maintenance. A VM
   path requires a real hypervisor/device/guest management design and hardware
   support, not host-provided execution disguised as native Dunit.
4. Only after a real workload works, evaluate Docker CLI/API interoperability,
   Compose-style workflows and eventually containerd/OCI tooling where
   compatible. Native Docker engine, Linux OCI conformance, Kubernetes and
   orchestration require separate acceptance. No claim until original tools
   and representative workloads actually run.

**Exit:** first native isolated service image with explicit CPU/memory/storage/
network limits and persistent volumes, reliable start/stop/remove/update and
resource reclamation; separately, a clearly scoped compatibility path for an
actual unmodified Linux container if and when supported.

## R12 — Performance, release, broad hardware and sustainability

- Preserve OP0–OP9 and complete outstanding measurements: consistent reference
  workloads, 1/2/4/8 CPU tests, mixed desktop and storage workloads, memory
  consumption, boot, input/presentation latency, frame timing, network
  throughput/recovery, service restarts. Report tail latency and resource counts
  with exact configuration; decide quantitative budgets from measured baseline.
- Physical: BM0–BM7 on named devices; installer, disk persistence, reference
  GUI and headless workflows, network, input/audio, sustained workload,
  suspend/recovery as claimed. QEMU-only results remain labeled. ARM device
  results are not inferred from x86.
- Release gates: reproducible Minimal/Desktop/Server images (and dual-arch
  image where supported), exact build provenance, release notes, packages,
  supported hardware/capability matrix, known issues and recovery instructions.
  Retain last-good images and verify upgrade compatibility separately.
- Keep architecture and user documentation, guides for source ports, driver
  contributors and SDK development. Add reasonable CI matrix and scheduled
  normal workloads, prioritize regressions ahead of new features.
- Maintain a compact core and modular optional drivers/runtimes; evidence
  for performance/size regressions, package deduplication and removable
  feature profiles instead of shipping every driver and language in RAM.

## Decision rule for advancement

Each phase has a named owner and observable gate. If an implementation
requires a new public contract, hardware not available, unqualified upstream
dependency, or incompatible license/firmware, record the blocker and continue
independent work rather than fabricate an implementation. The intended product
is a trustworthy, pleasant desktop and dependable server; release claims must
remain narrower than aspirations. Review the master plan monthly against
actual progress, remove obsolete sequencing only when its original requirement
is resolved, and keep the open-item index linked to actual source.

## Primary upstream references

- [Linux DRM/graphics documentation](https://docs.kernel.org/gpu/index.html),
  [Intel i915](https://docs.kernel.org/gpu/i915.html),
  [Intel Xe](https://docs.kernel.org/gpu/xe/),
  [AMDGPU](https://docs.kernel.org/gpu/amdgpu/index.html).
- [Mesa RADV](https://docs.mesa3d.org/drivers/radv.html),
  [ANV](https://docs.mesa3d.org/drivers/anv.html),
  [NVK](https://docs.mesa3d.org/drivers/nvk.html).
- [NVIDIA open GPU kernel sources and supported-device/firmware requirements](https://github.com/NVIDIA/open-gpu-kernel-modules).
- [WPE architecture and integration](https://wpewebkit.org/about/architecture.html).
- [Open Container Initiative specifications](https://opencontainers.org/) and [Docker Engine Linux daemon requirements](https://docs.docker.com/reference/cli/dockerd/).
These are upstream references, not statements of Dunit qualification.
