# Dunit OS technical roadmap

Updated 26 December 2026 (cross-architecture bootstrap). This is the canonical architecture, dependency and
acceptance plan. Implemented foundations do not close an entire milestone:
M4 persistence, M5 installed root, M6 release gates and M7 SDK completion remain
open. The [pre-SMP source review](docs/architecture/current-state.md) records the
earlier implementation. [Performance and SMP](DUNIT_OS_PERFORMANCE_ROADMAP.md)
tracks OP0–OP9, and the [platform roadmap](DUNIT_OS_PLATFORM_ROADMAP.md) tracks
the dynamic runtime, installed root and display qualification.
The [master roadmap](DUNIT_OS_MASTER_ROADMAP.md) consolidates multi-month desktop,
server, physical-device, language, package and container work, with a pinned
[open-item index](docs/roadmaps/master-open-items.md). Existing acceptance
criteria remain authoritative and unchecked items remain open.
Historical reports are evidence for their recorded commits, not fresh verification
of today's tree. Git history retains the superseded roadmap and vault.

`[x]` marks completed work with recorded verification. `[ ]` marks remaining
work or acceptance. Partial milestones contain both; a checked foundation does
not close its unchecked release gates.

## Purpose and architecture

Dunit is an independent desktop OS targeting x86_64 and AArch64: Green Tea Kernel, native Dunit ABI,
userspace services/apps, DunitFS and a configurable DWM desktop. It is not a Linux
ABI implementation. POSIX and the musl fork provide C source portability.

Limine hands BIOS/UEFI boot to the Rust `no_std` kernel and its Rust-owned
x86_64 HAL. The HAL owns hardware entry, GDT/TSS/IDT, syscall and context-switch
machine instructions inside Rust modules. The kernel links only its Rust
archive; userspace and host toolchain C remain separate.
The kernel owns memory/VM, process/thread scheduling, IPC, capability objects,
VFS/block storage and device mechanisms. `init` supervises userspace services.
Independent Rust/C ELF processes use `libdunit`, the native SDK or Dunit musl.
`gui_server` owns display/input master rights and software composition; the
accepted M7.9 design keeps DWM policy inside that userspace process on shared DSS
styles. A future external policy client requires layers/struts/policy and recovery
contracts first. The reference E1000 driver feeds bounded packet queues to
userspace `netd`. Browsers will use a separate sandboxed network service.

Desktop apps, layout, themes, icons, workspace rules and widgets belong in
userspace/configuration. The kernel does not contain the removed desktop loop
or application-specific policy. Apps/assets load from external `DUNITRD1` initrd;
boot splash is the remaining kernel bitmap. System/data programs must eventually
load from the installed disk rather than treating initrd-backed MemFS as a
finished installed root.

The early vision's egui/relibc/smoltcp/NetSurf choices and fixed memory maps were
superseded by the native runtime, musl fork, `netd` architecture and deferred
browser-engine decision. Its enduring requirements are hardware-layer separation,
isolated ring-3 Rust/C apps, validated ELF/syscalls, memory protection, IPC/shared
buffers, userspace composition, device interfaces and source portability.
The current kernel includes drivers/VFS; it is not a completed microkernel with
all drivers moved to userspace.

## Green Tea cross-architecture qualification

One kernel source tree produces two native ELF images and a single bootable
Minimal ISO. The gate `tools/dual_arch_smoke.py` checks the same ISO bytes on
x86 BIOS/UEFI and AArch64 UEFI GICv2/GICv3. The current qualified desktop
session is x86_64; an ARM bootstrap is not yet a release desktop.

- [x] Rust-owned HAL: x86 hardware entry/interrupt/syscall/context machinery
  has no separate C/NASM objects; ARM has native exception vectors, MMU,
  timer and interrupt handling. See [Rust HAL](docs/architecture/rust-hal.md).
- [x] Common PMM/heap, immutable initrd, private user roots, checked copies and
  range protect/unmap reclamation on both architectures. See
  [VM ranges](docs/architecture/common-user-vm-ranges.md).
- [x] ARM common MemFS root and read-only VFS namespace/open descriptions;
  native gate reads the actual archive files and validates cursor, pin and
  close behavior. This is not a general ARM process FD table yet.
- [x] Common monotonic clock and wait deadline registration; actual ARM GIC
  timer cancellation, FIFO completion and generation checks; x86 scheduling
  and wake handling retain their existing policy.
- [x] Opt-in ARM EL0 external SDK evidence: known/unknown unsupported calls,
  real initial stack, ClockGetTime, owned Read and isolated MemFS Write,
  fault/watchdog containment and queue generation checks on both GIC types.
  The private job requires nine scoped ELF admissions, then a separate actual
  VM-fault/pin witness; ordinary builds reject execution of the same modules.
- [x] Opt-in native execution of the unchanged ARM64 Minimal `calc` package
  loaded from the VFS, verified actual stdin/stdout/heap/Exit(0), isolated and
  reclaimed user root and owned streams. Its separate archive contains all
  four real Minimal ELFs; the same bytes with the feature disabled never
  execute a private app. This qualifies one bounded workload, not normal
  Process admission, dsh, dufetch or desktop support.
- [x] Private sparse and mixed user ranges: demand-zero translation fault
  resolution, real EL0 permission faults, frame-less reservation across 32 MiB,
  bounded OOM rollback and borrowed backing lifetime. Both GIC variants and
  the existing x86 VM suite qualify the mechanism, not production ARM mmap.
- [x] Two separately rooted native ARM64 SDK ELF fixtures yield and alternate
  on real GIC timer IRQs, preserve integer/SIMD/TLS/RAM state and reclaim
  both address spaces; verified alongside the actual calc workload.
- [x] The unchanged `fsck_dunit` package uses common read-only recovery
  decoding against actual immutable installer-formatted V2/V3 snapshots,
  checking clean/degraded/unrecoverable cases with exact CLI output and
  unchanged volume bytes. No mounted ARM disk, write path or generic Process.
- [x] Shared bounded descriptor slot ownership and task identity registry:
  x86 retains its existing process policy, while private ARM SDK fixtures
  bind actual owned streams and distinct task identities to separate roots.
  Exit retires roots and descriptor owners before result publication.
- [x] Private ARM blocked Sleep wakeup: one rooted task continues while its
  peer sleeps; the hardware timer wakes the blocked task at or after its
  deadline, with generation and root checks on both GIC types.
- [x] Opt-in sequential ARM secondary CPU bring-up: DTB topology and PSCI
  CPU_ON/OFF, per-CPU EL1 stack/TLS identity, local timer interrupt ACK/EOI,
  and exact reclamation. Native tests cover four CPUs on GICv2 and eight on
  GICv3. Default boots remain BSP-only; this is not live SMP scheduling.
- [x] Opt-in sequential secondary AP with private high-half translation:
  independent TTBR0/TTBR1, real high PC/SP/TPIDR, guard and EL0 denial,
  directed SGI1 ACK/EOI and local timer IRQ; exact power-off and MMU-root
  reclamation. Native GICv2/GICv3 and a prepublication OOM rollback test;
  default boots still do not bring up APs.
- [x] Opt-in native registered application identity: repeated admissions
  of the same SDK ELF return distinct actual task IDs even when physical
  roots are reused, and retire real FD/CWD/root/frame ownership before
  reaping. Scope remains private; no ordinary ARM Process admission.
- [x] Common current-directory and resource fact mechanisms: actual owned
  VFS namespace in x86 and narrow private ARM metadata, real PMM/heap/root
  counts and clock on both architectures. Complete SystemStats on x86 is
  retained; ARM refuses incomplete global process/IPC/NIC facts rather
  than inventing zero values or claiming dufetch support.
- [x] Opt-in simultaneous high-half AP qualification: all APs have distinct
  roots/physical arenas/coherent aliases and reach firmware ON + GIC-ready
  before directed SGI fanout. Actual GICv2 three and GICv3 seven concurrent
  APs; each handles SGI+timer and powers off. Negative two-AP withheld-SGI
  timer abort and multi-job OOM rollback reclaim all ownership. Not shared
  heap, concurrent task scheduling or production SMP.
- [x] Private parent/child wait on explicit admitted ELFs, real separate roots
  and owner-bound result after actual teardown. Both invalid-status destinations
  retain child Exit37; checked native wire consumes once. Existing x86
  WaitProcess status semantics retained; no generic Spawn or normal ARM Process.
- [x] Registered native ARM SDK owner uses real monotonic ClockGetTime and
  narrow explicitly granted read-only regular file: one pinned VFS backend
  identity, bounded local descriptors, independent cursors, checked copies
  and retirement. No ambient namespace access or global descriptor authority.
- [x] Opt-in coherent AP command/acknowledgment mailbox across simultaneously
  online private contexts: three exact generations and directed hardware SGIs,
  duplicate generation rejected and all owners powered off/reclaimed. See
  [ARM AP mailbox](docs/architecture/arm-ap-mailbox.md).
- [x] Opt-in AP-local translation break-before-make with actual BSP
  inner-shareable broadcast TLBI, observed EL1 translation fault before make,
  distinct old/new physical backing and broken-state abort. QEMU only;
  no general remote page-table editing or physical coherency qualification.
- [x] Opt-in actual AP EL1h asynchronous IRQ entry, complete GPR frame save/
  restore, real directed SGI and timer delivery. The subsequent bounded no_std
  Rust command leaf executes in its isolated high RX page with linked-ELF
  constraints; architectural entry/return and controlled fault code remain
  explicit Rust-owned assembly. No shared task scheduler or allocator.
- [x] Private grant-owned descriptors qualify local Dup/dup2 with actual
  shared OpenFile cursor and separate slot lifetime; native x86 semantics
  remain compatible. Registered private SDK Sleep blocks/wakes the same
  owner on a real GIC timer, verifies a generation before resume and retains
  the finite private watchdog/job limit. No generic Process admission.
- [ ] ARM native process lifecycle: normal ELF admission, task/FD ownership,
  dispatch and exit/reap, context switching, scheduling, IPC and wait sets.
  Private opt-in EL0 evidence is not a standard user session.
- [ ] ARM production PCI BAR aperture authority, DMA ownership/recovery,
  real block and display I/O, network, installed root and cross-platform
  release/installer qualification. Read-only discovery is not a driver.
- [ ] ARM SMP, demand-paging and dynamic runtime parity; native workloads,
  power/firmware and hardware coverage on named physical machines.

These items supplement the existing M/P/OP acceptance gates; they do not
replace or close them. No public ABI, rights or disk formats changed.

## Current foundations and explicit gaps

This section records the pre-SMP baseline. Follow the performance and platform
roadmaps for subsequent scheduler, runtime, memory and display results.

| Area | Implemented foundation | Open limits |
| --- | --- | --- |
| Boot | Limine BIOS/UEFI, deterministic Terminal/GUI configs, ISO/disk images, real initrd | Normal disk-backed root and complete first-boot profiles |
| Memory | PMM/VMM/growable heap, isolated ELF, safe user copy, anonymous/private file mmap/unmap/protect, W^X/guards/shared objects | Shared file mappings, demand paging/COW, dynamic loader/TLS, swap |
| Runtime | Preemptive UP, schedulable threads, FXSAVE x87/MMX/SSE, static TLS, futex, wait queues, clocks | Concurrent AP applications, priorities/accounting, AVX/XSAVE, signals/interruption, process-image exec/fork |
| Objects/ABI | Generated native ABI, bounded IPC with sender identity, narrowing-only handles, display/input exclusivity, process-owned Ethernet queues | Public release compatibility suite, edge/persistent wait-set, application sockets |
| Files | VFS/MemFS root, fd/cwd/file APIs, dup/pipe/fcntl/poll/ioctl and atomic spawn actions | Independent complete DevFS/ProcFS contracts, disk root, ownership/groups/permissions and links |
| Storage | AHCI DMA, direct PCI NVMe polling, legacy VirtIO polling, GPT policy/CRC, transactional AHCI/VirtIO/NVMe installer, DunitFS v2 by default, opt-in v3 Data with 1,024 nodes | Intel VMD, broader interruption/recovery and hardware coverage, and user provisioning |
| Desktop | Userspace compositor/DWM, TOML/DSS/Lua, shared themes, SDK GUI apps, clipboard/DnD, pointer modes | Session geometry across reboot, declarative whole-window effects, frame budget, IME/a11y/shaping |
| C | Static Dunit musl, native pthread subset, TinyCC on-device compile/link/run, thin generated C UI v1 | Secure entropy, broad POSIX/release gates, dynamic tier, in-memory TCC `-run` policy |
| Hardware | PS/2, PCI, framebuffer, AHCI/VirtIO, reference E1000 INTx, reboot/poweroff, AP boot/park and HPET/IPIs | Broader NIC qualification, complete USB/audio, modern VirtIO, ACPI battery/thermal/suspend |

AP boot/probes work up to eight vCPUs in the recorded TCG matrix; application
execution remains `dispatch_cpus=1`. HPET clock progress and PIT fallback are
validated, while timer events remain PIT 100 Hz. Realtime uses a valid Limine UTC
boot timestamp plus monotonic elapsed time; absent valid boot UTC it returns an
error. This is neither an RTC driver nor secure entropy. `AT_RANDOM` still uses
a bootstrap TSC seed and cannot support cryptographic/TLS claims.

## Contracts and verification

`abi/*.abi` generates Rust/C numbers, errno and rights. Preserve native register
calling convention, LP64 public types, endian/alignment and versioned wire
structures rather than exposing kernel-private or Linux structures. Specify fd/
handle lifetime/inheritance and reserved 0/1/2; process stack/argc/argv/envp/auxv,
page size/random seed/program headers; accepted ELF types/segments/load bias,
stack permissions, PT_TLS/RELRO/INTERP policy and feature queries. Human approval
is required for unapproved ABI/wire/rights/disk-format or system-policy changes;
see [contributor rules](.github/CONTRIBUTING.md#safety-and-compatibility).

All OS builds/boots/tests use `tools/qemu_test.py`; host model tests complement
native checks. Keep executable claims and source-linked required/forbidden
markers, warning budgets and artifact gates. A screenshot accompanies state/
serial assertions. Persistence requires complete VM stop/start, remount and
content/config hashes. Mark expected fault/unsupported cases explicitly; no
unexpected panic, FAIL, timeout or leaks. Unsupported API returns documented
ENOSYS/ENOTSUP rather than fake success.

The retained acceptance matrix covers ISO/disk × Terminal/GUI × BIOS/UEFI;
AHCI/VirtIO × clean/corrupt/full/power-cut; spawn/wait/kill/fault/preempt/thread/
TLS; IPC saturation/crash/close/rights/shared buffers; headless GUI conformance
plus native screenshots/input; static libc tiers; future isolated network and
browser-security tests. Preserve 10-minute smoke and multi-hour nightly stress
as longevity goals. Builds/QEMU sharing artifacts and Git mutations are serialized.

## M0 — truthful baseline and executable contracts

- [x] Maintain an English current-state snapshot and native ABI documentation.
- [x] Replace misleading boot claims with observable readiness/failure markers.
- [x] Enforce CI warning budgets and source-linked required/forbidden markers.
- [x] Verify the Terminal/GUI and BIOS/UEFI baseline through the shared harness.
- [x] Remove the unused Rust bootloader experiment; Limine remains the bootloader.
- [ ] Keep every working claim linked to its source/test and dated evidence.
- [ ] Version future process-entry, handle, GUI, libc and service decisions.
- [ ] Preserve repeatable baseline checks and lower warning budgets as debt clears;
  source-file existence is never acceptance evidence.

## M1 — kernel runtime prerequisites

- [x] Enable UP timer preemption, checked with CPU-bound parent/child without yield.
- [x] Give threads separate GPR, kernel stacks and FXSAVE state, sharing process
  address space and fd ownership.
- [x] Implement thread create/exit/join and isolate faults to the affected thread.
- [x] Block on sleep, IPC and timeouts without a userspace polling loop.
- [x] Implement anonymous VM partial unmap/protect, guards, W^X and shared-frame
  teardown; eager private file mappings retain their documented EOF limits.
- [x] Initialize independent Variant II static PT_TLS and FS.base per thread.
- [x] Implement atomic compare-and-park futex wait/wake with timeouts.
- [x] Provide capability memory/endpoints/display/input and narrowing-only transfer.
- [ ] Complete owned/locked/atomic global-state migration and SMP safety in OP1–OP3.

Depends on M0. Acceptance: preemption/starvation stress, distinct XMM/TLS/errno,
wait/wake races without lost wakes or busy waiting, mapping boundaries and kill/
exit resource cleanup. IRQ/lock inversion, FPU leakage and use-after-unmap must
be tested. Dynamic TLS/DTV, AVX, accounting/priorities and SMP are separate gates.

## M2 — GUI protocol and headless reference models

- [x] Publish the versioned gui-v1 binary specification and common codec.
- [x] Test framing/negotiation/errors, serials/namespaces and surface/buffer/
  configure/ack/commit lifetimes with deterministic headless models.
- [x] Test frame callbacks, focus/input/grabs, geometry and quotas.
- [x] Keep seeded malformed-byte/event tests and useful pure window/composition models.
- [x] Remove the obsolete egui process lifecycle.
- [ ] Freeze a public release contract only after its separate compatibility gate.

GUI contracts negotiate features and bound little-endian records and damage.
Shared XRGB8888/ARGB8888 buffers have explicit size/stride/offset/ownership;
clients receive capabilities, never the physical framebuffer. Ordinary and
privileged operations stay distinct. Validate framing/attachments, versions,
serials, directions/policy, state/namespace and geometry/quotas without partial
state mutation. Committed-scene hit testing, focus enforcement and frame
callbacks replace busy immediate drawing. GPU is a later backend.

Can be designed alongside M1; native integration depends on it. Acceptance:
malformed/stale/cross-client objects cannot damage the server, buffer bounds and
reuse are checked, focus/input ordering and replay are deterministic, fuzzing
cannot panic. Public release freeze remains a separate ABI gate.

## M3 — userspace compositor

- [x] Provide exclusive display/input authority and shared-buffer mechanisms.
- [x] Run gui_server as an ordinary ELF process with two isolated clients.
- [x] Implement software composition, frame lifecycle and focus/input routing.
- [x] Authenticate IPC senders in the kernel and use the common protocol codec.
- [x] Remove the kernel GUI, GUI1 and dead display-server crates.
- [ ] Complete the longer idle/load, resize-storm and GUI-service recovery matrix.

Depends on M1/M2. Acceptance: overlapping clients, resize storms, reuse, input
isolation, crash cleanup and 10-minute idle/load. Malformed clients disconnect,
stale objects fail explicitly and one app crash removes only its surfaces.
GUI-service failure must leave the kernel/recovery console usable; supervision/
restart/fallback is part of service integration. Do not rewrite composition in
the application widget layer.

## M4 — configurable DWM and UI runtime parity

- [x] Provide independent runtime crates for TTF text, DUI retained/two-pass layout,
  DSS cascade/tokens/states/motion, widgets and software painting.
- [x] Implement interactive windows, panel/dock/launcher/tray, quick settings,
  notifications, workspaces and the switcher.
- [x] Resize from every edge/corner with app-specific minimum content sizes;
  verify raise, move, maximize/restore, minimize, close/reopen and keyboard input
  through real pointer/key events and captured frames. Calculator's complete
  keypad remains usable at its configured minimum.
- [x] Show live processes in tray/monitor counts, including blocked tasks;
  verify changes across application launch, minimize, close and reopen.
- [x] Honor disabled session restore for loading, remembering and saving geometry;
  keep the saved store when toggling the policy off.
- [x] Ship Terminal, Files, Calculator, Monitor and Settings; run userspace dsh over PTY.
- [x] Share validated configuration between setup and Settings.
- [x] Run native Lua/luac and isolated policy/event workers with deadlines and
  working-geometry fallback. TOML owns policy, DSS appearance and Lua behavior.
- [x] Load app/widget manifests, fonts, wallpapers and five Chameleon icon themes
  externally, with shared static SVG/bitmap scale, aliases and fallback.
- [x] Verify pointer geometry and display mode switching through 3072×1920.
- [x] Qualify late surface recreation after actual modesets and explicit
  unmap/terminal disconnect without retaining invisible input-blocking windows.
  Native VGA and VirtIO-GPU 2D verify frame/release acknowledgments, placement
  and lower-window input ownership; no GPU physical or whole-scene FPS claim.
- [x] Qualify bounded CPU compositor damage for occluded clients and mixed
  visible patch batches; preserve every client frame/release acknowledgment
  and reveal the exact most recent content. Native 1920×1080 comparison
  and forced shared-present error recover through a fully painted CPU frame.
  This is not a whole-scene frame-budget or physical GPU qualification.
- [ ] Expand SVG features only with their own conformance; the static profile is bounded.

Use stable UI IDs and Row/Column/Stack/Grid/Scroll constraints, common widgets,
capture/bubble events, keyboard focus, cascade defaults→theme→class→state and
native property interpolation. TOML/DUI/DSS schemas need independent versions,
size/depth limits and offline linting. Reload is parse→validate→resolve→dry
layout→atomic swap; retain last-known-good on failure. Configuration must change
runtime behavior, not just parse successfully. Filesystem watching remains a
future event facility; explicit reload exists.

- [x] Prove floating window drag/resize geometry persistence across two native
  DWM boots with a real DunitFS Data volume; stored geometry, restored client
  size and pixel hash match. Surface retirement during resize does not lose
  the session geometry; crash-atomic multi-file restore remains separate.
- [ ] Finish persistent user profiles after M5 installed-root work.
- [ ] Provide filesystem change events; explicit reload already exists.
- [ ] Complete accessibility, shaping/IME and whole-scene frame budgets.

Acceptance: full feature parity, keyboard-only use, malformed reload rollback,
1024×768/1600×900/HiDPI visual/layout tests and animation timing; persistent
configuration/session hashes across stop/start. Appearance changes require no
kernel rebuild. Brightness UI eventually uses display/power service control.

## M5 — installed root, provisioning and recoverable storage

- [x] Validate GPT ESP/Dunit System/Data policy, excluding foreign partition types.
- [x] Supply real initrd/service manifests, supervision/restart budgets and
  `/persist/.provisioned` state.
- [x] Implement DunitFS v2 bitmap/extents, directories, rename/unlink, timestamps/
  mode, fsync, generations/metadata COW, fsck and degraded read-only mount.
- [x] Run transactional validate→partition→format→copy→verify→boot-config→sync
  installation with rollback.
- [x] Support AHCI/VirtIO installation paths and BIOS/UEFI profile/image manifests.
- [x] Boot a disk written by the guest installer on legacy VirtIO in SeaBIOS
  and OVMF with the ISO detached. Write and sync 128 KiB in the first disk
  boot, then check its hash, contents and clean fsck in the second boot.
  [VirtIO installer assertions](tools/m7_installer_virtio_markers.json) ·
  [Persistence fixture](userspace/ctests/musl_persist.c)
- [x] Install to an explicitly confirmed writable NVMe namespace with 512-byte
  logical sectors. Boot a 256 MiB test disk from its ESP under OVMF and verify
  `/persist` readback and clean fsck. The installer rejects 4Kn targets before
  writing.
  [NVMe installer suite](tools/test_nvme_install.py)
- [x] Reserve the DunitFS metadata slot before writing GPT and reuse it for
  formatting and verification. With 512 MiB of guest RAM and a sparse 2 TiB
  image, the installer rejected the target, auto-mount reported allocation
  failure, and `fsck` returned `ENOMEM`. The content checks passed on NVMe
  and AHCI. [Allocation failure suite](tools/test_dunitfs_memory.py)
- [x] Preserve the last confirmed DunitFS metadata generation when a
  superblock write fails and `fsync` retries. Host faults covered a partial
  mirror write, a second short write during retry, and a short first write.
  A subsequent successful retry restored both superblock copies.
  [Recovery regression](tools/dunitfs_resize_host.rs)
- [x] Honor VirtIO read-only disks in device metadata, block writes and installer
  validation; rejected writes keep reads available and leave the image unchanged.
- [x] Qualify the installed System candidate diagnostic before /persist discovery.
  The kernel matches both Limine GPT UUIDs against one readable primary GPT,
  requires the boot partition to be an ESP, and requires one Dunit System
  partition on that disk. Identity conflicts produce a reason instead of a
  candidate. This is read-only topology evidence, not a filesystem check,
  trusted payload, or a mount decision. Minimal passed BIOS/UEFI × AHCI/VirtIO
  in QEMU/KVM, with a separate Live UEFI boot reporting no GPT identity.
  [Installed boot assertions](tools/m5_boot_gpt_markers.json)
- [ ] Preserve partition/device identity, bounds and explicit authorization on real disks.

- [x] Boot the opt-in Installed Minimal session with root, unprivileged static
  init, a terminal service, and native applications from a read-only System
  volume, separate from the ESP rescue archive. All four BIOS/UEFI ×
  AHCI/VirtIO lanes start `calc` from the disk-only shell and check persistent
  Data and volatile mounts after two resets.
  [Installed-session fixture](tools/test_installed_session.py)
- [x] Qualify a fresh Installed Minimal image with opt-in read-only System
  v3 and explicit Data v3 in the named software lanes. Verify exact asset
  persistence after two resets and reject a torn System mirror without
  writes. BIOS/VirtIO is unqualified; regular images stay v2 by default.
  [Named guest results](docs/installed-minimal-v1-image.md)
- [ ] Extend disk-backed init, services, apps and assets beyond Installed Minimal.
- [ ] Enforce a read-mostly system volume and complete system/user provisioning.
- [ ] Implement ownership/groups/permissions, links and orphan cleanup.
- [x] Scale metadata beyond 64 nodes and pass the 1,000-file acceptance scene.
  Opting into Data v3 alone leaves System and the default format at v2.
  BIOS/UEFI × AHCI/VirtIO verified 1,000 synced files through both listing interfaces,
  explicit node-limit errors, rename/unlink and reuse, and clean read-back
  after two resets per lane. This does not cover physical power loss.
  [Scale acceptance](tools/test_dunitfs_scale.py)
- [x] Qualify v3 metadata recovery after reported write errors. Host checkpoints
  cover interruptions at all six publication phases. BIOS/AHCI and
  UEFI/VirtIO test one error each at the inactive slot, first header, and
  mirror. The first two preserve the old tree; the last exposes the new tree
  and an explicit sync repairs its mirror without advancing the generation.
  [Recovery fixture](tools/test_dunitfs_recovery.py)
- [ ] Complete interruption/recovery coverage, including physical power loss
  and broader storage configurations. Initrd-backed MemFS and writable
  /persist do not close installed-root acceptance.

Target hierarchy: `/system/{bin,lib,share,services}`, `/apps/<id>`,
`/users/<uid>/{home,config,data}`, `/var/{log,lib}`, volatile `/run`, device
namespace `/devices` and diagnostics `/proc`. Current `/app`/`/assets` come from
initrd, `/tmp` is volatile and `/persist` holds durable data/config; migrate these
through an explicit installed profile rather than pretending it already exists.
DunitFS needs version/feature/backup-generation contracts and bounded recovery;
full POSIX, snapshots, network/distributed FS and ext2/FAT root substitution are
outside the first storage milestone.

Acceptance: two-reboot content/config hashes, directory/rename/unlink persistence,
1,000 files/large files, empty/sparse-file policy, disk-full and corrupt CRC;
metadata power-cut points recover old or new state, never a mixture. BIOS/UEFI ×
AHCI/VirtIO disk boot works without ISO or installer modules, with explicit
recovery/read-only behavior on damaged volumes. Kernel contains no app binaries.
Base storage can proceed alongside M1–M3; M4 persistence and M6 disk tools depend
on it. DunitFS v1 must not be the sole copy of valuable data.

## M6 — native static musl and C toolchain

The static core and the dynamic C loader are implemented. Release compatibility
and broader profiles remain open. The [platform roadmap](DUNIT_OS_PLATFORM_ROADMAP.md)
tracks dynamic profile qualification and the C++ toolchain.
The complete pinned `dunit-musl` fork is primary; relibc/newlib are comparison
fallbacks only if a technical spike finds a fundamental blocker. Preserve
upstream provenance/licenses, controlled generated delta, unsupported source
subsystems and regular bug/security updates. Concentrate changes in crt/native
syscall/error/structure adapters, VM/fs/process/thread backends; retain generic
CPU/ISO C code and avoid scattered Dunit conditionals or upstream reformatting.
Kernel never consumes Linux numbers/structs or public musl structs.

- [x] Build logical x86_64-dunit through the static compiler-driver/LLD flow.
- [x] Stage crt1/crti/crtn, public/native headers and libc.a.
- [x] Provide compiler/ar/strip wrappers and SDK version/license metadata.
- [x] Reject host headers/libraries and generate CMake/Meson/Autoconf cross files.
- [x] Invalidate stale sysroots through source/compiler fingerprints.
- [x] Record an identical clean/offline libc archive rebuild.
- [ ] Rehearse upstream upgrades and publish a versioned release capability profile.
  Full GCC or Rust-on-device ports are not prerequisites.

Profiles and remaining gates:

- [x] Profile A: crt/init/main/exit, fd 0/1/2, stdio, strings/math/conversion,
  constructors, arguments, environment and auxv.
- [ ] Maintain Profile A startup/stack/BSS/error/invalid-pointer conformance.
- [x] Profile B: mmap/unmap/protect, allocator without Linux brk, zero-fill/alignment,
  monotonic time and valid-boot-UTC realtime.
- [x] Expose kernel random bytes through `GetRandom`, `getentropy` and `AT_RANDOM`.
  [Runtime verification](tools/m6_ldso_markers.json)
- [ ] Extend fragmentation/OOM/protection/clock-edge coverage and qualify the
  entropy sources on the reference PC.
- [x] Profile C: buffered FILE, open/read/write/seek/stat/cwd/directories/rename/
  unlink/fsync/truncate and strict flag/error adapters.
- [ ] Run libc/tools from installed root and complete ownership/accounts/storage matrix.
- [x] Profile D: native posix_spawn argv/env/cwd, pipes/dup/redirection/fcntl/poll/
  ioctl and atomic ordered open/close/dup2/chdir actions.
- [ ] Implement process-image exec/fork only after their contracts; reject unsupported
  spawn attributes until supported.
- [x] Profile E: native thread/TLS/futex, create/join/detach, errno, mutex/condvar/
  rwlock/once/barrier and heavy-resource reclamation.
- [ ] Define owner-death, cancellation/interruption and broader thread-primitives policy.
- [x] Profile F: validate static and dynamic ELF artifacts through their build
  gates and keep host libraries out of both. [Build rules](Makefile)
- [x] Validate mapped `AT_PHDR` before loading static ELF segments. Retain the
  static stack-table fallback for images without a mapped program header table.
  [Loader verification](docs/verification/op3-filecap-elf-2026-11-21.json)
- [x] Construct a load plan before mapping ELF segments. Check segment
  placement, file ranges, permissions and entry point. Exercise rebasing for
  `ET_DYN` and validate the `PT_INTERP` record before using it in the load plan.
  [Load plan verification](docs/verification/op3-pty-elf-2026-11-22.json)
- [x] Run an opt-in native interpreter handoff in the boot-smoke image. Map
  the main image and interpreter with nonoverlapping ranges, enter the
  interpreter in ring 3, verify `AT_BASE`, `AT_ENTRY`, and `AT_PHDR`, and
  reach the main entry with the expected exit status.
  [Native handoff verification](docs/verification/op3-pipe-handoff-2026-11-22.json)
- [x] Extend the test overlay to load one `DT_NEEDED` dependency using native
  file and memory syscalls. The test interpreter applies `R_X86_64_RELATIVE`
  to the dependency and binds `R_X86_64_JUMP_SLOT` in the main image. The main
  verifies the imported call and relocated data.
  [Native dependency verification](docs/verification/op3-heap-dso-2026-11-22.json)
- [x] Package the musl interpreter and exercise PIE/`ET_EXEC`, dynamic TLS and
  shared-library loading through the [native C loader suite](tools/m6_ldso_markers.json).
- [x] Exercise selected signal delivery, interruption and restart behavior.
  [Signal suite](tools/m6_signal_markers.json)
- [ ] Complete signal/timer and socket coverage, qualify the dynamic release
  profiles and decide the scope of process-image exec/fork and COW.

`pthread_cancel`/asynchronous cancellation explicitly fail ENOTSUP. Preserve
explicit errors for unsupported process operations. Fork requires COW and
defined multithreaded semantics if software demand justifies implementing it.

Acceptance: host-independent static ELF hello/args/env/files/malloc/spawn/pthread
suites on Dunit, 1,000 join and detached cycles, contention/timeouts/TLS/preemption
and threaded allocator stress; static ELF gates reject executable stacks/W+X,
unexpected DYNAMIC/INTERP/unresolved symbols. Persistence checks content after
power cycle. Retain pinned upstream libc-test subset and full unsupported-case
inventory with reasons/owners; subset success is not broad POSIX conformance.

- [ ] Verify previous-release binaries and freeze ABI/libc release contracts.

Network and dynamic suites stay separate from static/thread/persistence gates.

The recorded M6 repair passed 40 contracts/73 commands/175 required markers with
no forbidden markers; the prior pipe regression was fixed. Its 128 KiB persistent
hash and thread reclamation establish those slices, not secure randomness,
installed root or a complete POSIX release. See [M6 readiness](docs/architecture/current-state.md#historical-validation).

## M7 — native application SDK

Partial overall. The approved runtime is `no_std + alloc` over `libdunit`;
full Rust std remains a separate port. An explicitly experimental, host-crossed
[stage-6 std witness](tools/fixtures/rust_std_public/README.md) runs ordinary
Rust main, time, allocator, threads and synchronization on Dunit in BIOS/UEFI
TCG guests; it retains restricted_std and does not change the production SDK.
The separate [stage-7 filesystem witness](tools/fixtures/rust_std_fs/README.md)
adds real native file descriptors, file type/size, bounded short I/O,
positioning, cloning, truncation and unlink in volatile BIOS/UEFI tests.
Permissions/timestamps, atomic rename, directory enumeration and broad
filesystem semantics remain unqualified.
The separate [stage-8 environment witness](tools/fixtures/rust_std_env/README.md)
adds real process-local cwd, relative file paths and live native libc
environment variables with owned byte-preserving snapshots; process launch
and native rustc/Cargo remain unqualified.
The separate [stage-9 process witness](tools/fixtures/rust_std_command/README.md)
adds explicit absolute-path native posix_spawn, inherited stdio, child cwd/env
and actual cached wait/try_wait; pipes, active kill, and PATH resolution
remain unqualified.
The separate [stage-10 pipe/capture witness](tools/fixtures/rust_std_capture/README.md)
adds native pipe ownership, explicit piped stdio and bounded concurrent stream
draining with actual EOF/reaping; full SMP KVM and redirection beyond pipes
remain unqualified.
On-device Rust compilation still requires its own rustc/toolchain work. Low-level ABI/kernel/C
fixtures stay on libdunit. Services (`gui_server`, `init`) consume lower shared
runtime/protocol APIs. Applications migrate fully to SDK, retaining functionality
and removing duplicate handshakes, unsafe entry and manual standard controls.

The 17 November thread/sync slice (`c08a900`) and initial private E1000
bring-up (`80c53ef`) have [integrated verification receipts](docs/verification/multitrack-2026-11-17.json).
The [follow-up slice](docs/verification/multitrack-progress-2026-11-17.json) adds
standalone SDK packaging/offline relocation checks, interruptible syscalls and
private external INTx exchange. Neither slice closes the remaining M7 or M8
release gates.

### M7.1 — wait-set

- [x] Implement WaitSetWait (89) for call-scoped level-triggered IPC, timer/deadline,
  file/pipe/PTY and child-exit readiness, with safe wrapper and owning event loop.
- [x] Preserve tokens, timeout/fd identity/deadlines and cancellation via IPC.
- [x] Keep previous IPC/futex/wait/poll calls compatible.
- [ ] Add edge/persistent registration and broader integration.
- [ ] Add socket readiness after M8.

Acceptance: pipe/IPC/timer wake returns the correct token, close produces hangup,
timeouts/lost-wake races pass and real event loops block without polling.
Depends on M1; future contract expansion needs approval.

### M7.2 and M7.3 — runtime, tooling and app manifest

- [x] Provide CLI/TUI/GUI cargo dunit new/build/run/test through the shared harness.
- [x] Supply native #[dunit::main] argv/env/panic/exit and compiler-collected tests;
  empty suites, Err and panic fail explicitly.
- [x] Provide owning fs/process/time/io/env/args/stats and shared Error/errno APIs.
- [x] Validate dunit.toml v1 identity/name/icon/kind, exact Cargo binary target and
  unique requested capabilities; declarations grant no rights.
- [x] Feed launcher/dock/startup through packaging and a shared userspace catalog.
- [x] Launch CLI/TUI with configured Terminal and separate argv/PTY, without shell
  interpolation.
- [x] Implement deterministic standalone SDK packaging, safe verified installation,
  offline CLI/TUI/GUI builds and relocation with projects; retain one delegated
  OS harness for native run/test. See [distribution contract](docs/sdk/standalone.md).
- [x] Verify standalone native CLI/C execution and GUI run/200-frame tests through
  the delegated harness, including the unchanged 32 MiB memory budget.
- [ ] Finish remaining legacy-catalog migration.
- [x] Provide owning SDK threads, joining handles, futex mutexes and condition variables
  over the existing ABI; see [thread/sync limits](docs/sdk/threads.md).
- [ ] Provide the future dunit::net backend.

Acceptance: generated apps have no unsafe/extern-C/raw entry and cross-build,
package and run with checked output/window;
`cargo dunit test` supplies its own markers. At least one migrated real app uses
this route. Capability declaration, cwd/env, spaces in paths, CLI/TUI input,
child cancel/exit and cleanup must retain native checks.

### M7.4 and M7.5 — typed UI, shared styles and effects

- [x] Provide owning Component/update/view with retained stable control keys,
  layout/style/tree diff, old/new damage repair and clipped repaint.
- [x] Reuse shared buffers, skip no-op frames and own configure/resize/input/frame/
  close lifecycle through Window/ComponentWindow.
- [x] Propagate real texture/composition/present damage for stable opaque/unscaled/
  unobscured scenes; use full composition for overlap/effects/scene changes.
- [x] Keep the existing gui-v1 wire format.
- [x] Share typed DSS colors/fonts/spacing/radii/borders/gradients/shadows/clips and
  client-canvas backdrop blur, preserving model and last-good light/dark appearance.
- [x] Sample, retarget and reduce stable-key timed transitions through wait-set.
- [ ] Complete nested component lifecycle and geometry/full-widget animations.
- [ ] Provide declarative whole-window transparency/blur/rounding without manual ARGB.
- [ ] Expand adaptive assets/manifests, visual references and static SVG features.
- [ ] Add complex text shaping/IME as later work.

Acceptance: message sequences prove model/tree state; incremental/full pixels
match, old shadows/blur sample regions repaint correctly, tiny changes bound
composed pixels and no-op sends no frame. Default apps in both themes pass pinned
font/scale goldens with no private appearance literals; theme change repaints all
token areas. Whole-scene transparent-window ≤16 ms remains an unachieved target,
tracked with reproducible performance evidence rather than average FPS.

### M7.6 — widget behavior

- [x] Implement push/toggle/check/radio/switch controls.
- [x] Implement controlled Input/Textarea, grapheme/word/line selection, soft wrap,
  undo/redo, password/readonly and limits.
- [x] Share two-axis scrolling, selection autoscroll and auto-hide behavior.
- [x] Provide horizontal/vertical sliders, integer spinboxes and progress/busy states.
- [x] Provide select, menu bar/submenus/context menu and tooltips.
- [x] Provide tabs/splitter/toolbar/status/dialog/modal/message box.
- [x] Virtualize list/tree/table with stable selection/expansion/sort/F2 rename.
- [x] Provide Open/Save/Directory file pickers.
- [x] Share state-aware flex/grid, capture/bubble stop/prevent, scoped mnemonics,
  roving focus, lifecycle cancellation and paint/hit geometry/styles.
- [x] Pass recorded event/model, native gallery, 10,000-row bounded-viewport and
  light/dark/restore exact-pixel widget acceptance.
- [ ] Define cross-surface popups/global grabs and inter-window modality.
- [ ] Provide accessibility/IME services; role labels alone do not establish them.

Each control specifies state transitions, pointer/keyboard/focus/resize and role/
label metadata. Negotiated key-up/focus snapshots, queued short pointer events,
modifier snapshots and Normal/Confined/Locked pointer modes preserve legacy
clients and release capture on focus/workspace/escape/fault. Window-relative raw
deltas remain distinct from screen-clamped coordinates.

Widget acceptance is recorded complete: event/model tests, real native gallery,
10,000-row virtualization bounded by viewport, light/dark/restore exact pixels.
System clipboard is M7.7; GUI migration is M7.11. Cross-surface popups/global grabs,
inter-window modality and IME require separate contracts; role labels do not
claim an accessibility/IME service. Widget-only tests cannot close all of M7.

### M7.7 and M7.8 — transfers and protocol ownership

- [x] Centralize CAP1/INP1/RLD1/NOT1, GUIC and generated XFR1 transfer values.
- [x] Deliver committed-buffer damage to CPU textures and framebuffer presentation;
  CI rejects duplicated control tags.
- [x] Broker typed text/files/images/custom-MIME clipboard/DnD in gui_server.
- [x] Negotiate copy/move/link, capture/feedback/highlighting and on-demand shared data.
- [x] Transfer owned/RAII attenuated file/directory capabilities to file targets and
  quoted paths to text targets, retaining authorization and rollback across IPC.
- [x] Remove Files' private clipboard.
- [x] Pass the recorded 49 ordered source/target pairs across seven production apps.
- [ ] Expand the matrix with each new catalog entry; completed transfer does not
  imply a revocation contract.

Acceptance recorded complete: all 49 ordered source/target pairs among seven
production GUI apps, with new catalog entries failing incomplete matrix coverage;
real file contents/shell output, multiple files/Unicode/quotes, workspace crossing,
new-process open, source/target crash, clipboard persistence after source exit,
Escape/unsupported without data delivery, readonly/password fields and DunitFS
sync/reboot. Unsupported file Link or cross-backend Move remains explicit and
must not be imitated by copy. No duplicate wire definitions or handshakes.

### M7.9 — compositor shell decision

- [x] Keep the accepted compositor-hosted shell in gui_server on shared DSS.
- [x] Share palette/metrics/cursor/shadow/control geometry and atomic candidate validation.
- [x] Save only intentional Settings overrides, preserving DSS inheritance,
  independent tables/comments and no-op files.
- [x] Exclude format arithmetic/resource limits appropriately from appearance gates.
- [ ] Meet the ≤16 ms whole-frame goal; recorded 21 ms markers do not meet it.
- [ ] Define external layers/struts/policy/restart contracts before shell extraction.

A normal external SDK-client probe established isolation/publication/boot/recovery,
not a complete shell replacement. External layers/struts/policy/restart contracts
are absent, so extraction is deferred. The compositor is not rebuilt on widgets.
Recorded 21 ms frame markers did not meet the ≤16 ms goal; input series include
slower runs and do not establish universal speedup/non-regression.

### M7.10 — thin generated C SDK

- [x] Provide dunit.h/libdunit_ui.a over the shared Rust widget/style/render runtime.
- [x] Generate C/Rust records/constants/callbacks/layouts/exports/signatures from
  runtime/dunit-c/api.json and the existing ABI/protocol owners.
- [x] Keep C model/update data separate from SDK input/focus/render ownership with
  bounded copied/borrowed lifetimes and error/reentry/reopen rules.
- [x] Expose core/checkable/radio/disabled, layout/styles/text/numbers/progress/menus,
  collections/workspace/file-picker and clipboard/DnD/file-capability APIs.
- [x] Protect additive C ABI v1 through snapshots and an old object surviving a
  forced Rust rebuild and guest link-only execution.
- [x] Verify native TCC compilation and exact Rust/C pixels through one toolkit.
- [ ] Keep image/ESP size and future C ABI changes within measured compatibility gates.

- [ ] Decide in-memory tcc -run/JIT policy independently. Existing RW→RX mprotect
  does not approve a new executable-memory privilege model.
- [x] Compile with file-based tcc -o and launch through native spawn.

Future C ABI changes follow version/compatibility gates; do not duplicate the
Rust toolkit.

### M7.11 — migration completion

- [x] Migrate calc, dufetch and Monitor to native APIs, and portable wc_demo to C headers.
- [x] Migrate all seven GUI clients to retained SDK controls and shared special canvas.
- [x] Remove obsolete entry/panic, GUI handshakes/buffers, standard controls, font
  loaders, raw PTY and protocol copies with before/after regressions.
- [x] Use runtime facts in dufetch rather than invented identity literals.
- [x] Migrate dtop to SDK entry/stream helpers and measured memory/process counters;
  report CPU usage unavailable and support a terminating --once snapshot.
- [ ] Define a versioned identity/uname source.
- [x] Migrate dsh and fsck_dunit to native SDK entry/streams/files/environment/
  diagnostics/process/PTY/time APIs; preserve cooked input and report exit codes.
- [x] Migrate init service I/O, filesystem, owned-child supervision and time to
  SDK lower layers; preserve its explicit entry and never-exit panic policy.
  Prepared-child recovery, restart budgets and single fallback reaping are checked.
- [ ] Finish remaining CLI/TUI/service lower-layer migration.
- [x] Migrate Setup to SDK entry and buffered I/O; reuse the desktop settings
  parser, staging rules and import paths.
- [x] Migrate BMP Viewer and Image Demo to owned SDK display leases. Submit
  each image as one bounded raster; compare the native BMP capture pixel for pixel.
- [x] Deliver owning SDK thread/synchronization APIs with guarded stacks, typed
  results and native join acknowledgement before reclamation.
- [x] Deliver standalone SDK packaging and verified offline relocated builds.
- [x] Verify native GUI frame/resource acceptance; prepare compositor resources
  before client bootstrap and publish the first callback after framebuffer present.
- [ ] Close final M7 acceptance with real cargo dunit apps and completed source-of-
  truth migration, without duplicate raw entry/GUI lifecycle/hit-test.

Preserve each program's existing outputs/markers when removing its implementation;
keep changing counters variable while validating their format. Migration must
improve usability while preserving behavior, not just rename wrappers.

M7 order: wait-set/runtime decisions → tooling/manifest → typed UI/themes/widgets
→ shared protocol → transfers → compositor styles/decision → C bindings → full
migration. M7 supports M8 wait-set/network/service APIs, M9 apps and M10 browser;
independent design can proceed, but releases cannot bypass these dependencies.

## M8 — networking and platform services

Network reliability, bounded ownership and useful operator diagnostics are a
primary direction for the native workstation. See the [network-first acceptance
roadmap](docs/network/network-first-roadmap.md); broader policy and existing ABI
contracts remain distinct.

The reference QEMU E1000 has a kernel-owned DMA and INTx path with copied
packet queues for an authorized userspace service. The initial supervisor
grants the device only from an immutable boot catalog. The default netd service
opens the queue, acquires DHCPv4 unless the image supplies static IPv4, and
serves ARP/ICMP on the configured address. See
[native packet queue](docs/network/native-packet-queue.md) and
[private bring-up diagnostics](docs/network/e1000-bringup.md).

The kernel owns PCI/MMIO, DMA-safe memory, reset, IRQ and bounded RX/TX. Netd
owns protocol and interface policy. Ordinary applications need native service
sockets/resolver APIs and musl adapters. Shared CPU rings are a later optimization
after measuring the copied path. The copied interface also serves the added
Intel profiles, RTL8139, RTL8168H XID `541` and transitional VirtIO-net.
[Controller matrix](docs/network/native-packet-queue.md#ethernet-controllers)

The [stock DWM Live gate](docs/network/terminal-diagnostics.md#stock-image-qualification)
covers virtual Ethernet DHCPv4 and Terminal diagnostics only. It does not
close M8 or N6, or grant ordinary sessions network status access.

### N0 — E1000 packet I/O

- [x] Implement the private reference diagnostic: bounded DMA descriptors/buffers,
  wrap/payload/completion/reset/reclaim and production discovery without ambient
  bus mastering. PHY polling remains diagnostic only.
- [x] Add a private opt-in bounded INTx drain, CPU receive queue and external
  transformed-payload exchange through the shared harness. Require both guest
  success and 103 checked host responses; test ring wrap, reset and DMA reclaim.
  Native TCG checks cover 2/4/8 vCPUs; full N0 gates below stay open.
- [x] Add the approved copied packet ABI, boot-catalog grant, and process-owned
  non-inheritable E1000 queue with read/write/poll/wait-set and fail-closed stop.
  Route the reference service through that queue. Broader hardware qualification
  and application sockets remain open.
- [x] Exercise the six Ethernet models in QEMU with BIOS and UEFI. Verify frame
  exchange, stale queue revocation and a supervised service restart on each.
  [Wire verification](docs/network/native-packet-queue.md#wire-verification)

- [x] Qualify reset/register/MAC/link and common DMA ownership for the
  supported Intel QEMU reference models, with inherited bus mastering stopped
  before BAR acquisition and retirement only after confirmed reset and ring
  pointer clear. See [native controller ownership verification](docs/verification/e1000-ownership-2026-12-26.md).
- [x] Qualify bounded RX/TX descriptor ownership, head/tail publication and
  recycling for those models; checked wire exchanges and process queue
  restart on both BIOS and UEFI. Broader physical hardware remains open.
- [x] Qualify bounded lost-INTx and TX-stall recovery on the reference model:
  actual QEMU IRQ mask and PCI BME removal, fail the stalled session, retain
  DMA until confirmed stop, and supervise a fresh queue. See
  [watchdog verification](docs/verification/e1000-watchdog-2026-12-26.md).
- [x] Qualify ordinary actual virtual carrier down/up on stock netd over
  reference E1000 and modern-only VirtIO PCI. Static address/route/DNS are
  withdrawn and re-probed; active sockets retire, same-name DNS is resolved
  anew, and a fresh TCP/UDP exchange succeeds without a service restart.
  [Native carrier recovery verification](docs/verification/network-carrier-recovery-2026-12-26.md).
- [x] Qualify ordinary DHCPv4 carrier recovery on reference E1000 and
  modern-only VirtIO PCI. A real link cycle retires the old lease, routes,
  resolver state and active sockets; distinct legitimate DHCP acquisition
  restores a changed address and DNS server, with exact fresh TCP and UDP.
  [Native DHCP carrier verification](docs/verification/network-dhcp-carrier-recovery-2026-12-26.md).
- [ ] Extend the reference ownership/reset matrix to physical Intel hardware,
  other PCI transport and interrupt modes.
- [ ] Qualify MSI/MSI-X and bounded IRQ drain/moderation alongside the existing
  legacy INTx and timer polling modes.
- [ ] Handle malformed/oversize frames, link changes, stalls/exhaustion/reset.
- [ ] Count packets/bytes/drop causes/checksums/full queues/resets/transitions.

Acceptance: bidirectional frame path,
ring wrap/starvation/completion/link-toggle/interrupt-storm/reset tests and
10-minute flood without DMA corruption/leaks; guards and ownership assertions.

### N1 — Ethernet, ARP, IPv4 and ICMP

- [x] Add a bounded userspace reference core for Ethernet II, ARP resolution,
  fixed-header IPv4 and ICMP echo, consumed by host tests and a native logical
  peer diagnostic. See [scope and limits](userspace/net-core/README.md);
  this does not close NIC transport, routing or production N1 acceptance.
- [x] Add bounded connected/default routes and longest-prefix next-hop selection
  to the reference core. Gateway ARP retains the final IP destination, interface
  MTU is enforced, and route errors precede neighbor mutation. Native logical
  diagnostics check the bytes; production interface/transport policy remains open.

- [ ] Validate Ethernet II sizes/padding/types; reject bad/unknown frames early.
- [ ] Bound ARP INCOMPLETE/REACHABLE/STALE retry/expiry/poisoning policy.
- [ ] Validate IPv4 version/IHL/length/checksum/TTL/protocol/address.
- [x] Install the connected route and configured gateway in stock netd.
  Use longest-prefix selection for validated DHCP classless gateway routes
  and verify off-link return traffic through E1000.
- [ ] Define MTU/TX fragmentation and bounded-or-deferred RX reassembly.
- [ ] Rate-limit ICMP echo/unreachable/time-exceeded and provide logical loopback.

Acceptance: ping gateway/host on ARP miss/hit/expiry,
bad lengths/checksums/TTL, route/ARP timeout, MTU/fuzz cases without service panic.

### N2 — UDP, DHCPv4 and DNS

- [x] Add UDP checksums, port demultiplexing, ephemeral allocation and bounded
  queues to the logical peer core. Exercise bind, connect, send, receive and
  readiness through the host and native diagnostic.
- [x] Add bounded DNS A/AAAA/CNAME parsing, compression, TTL caching and query
  validation/retry/timeouts over the logical UDP core.
- [x] Exercise native ARP, ICMP and UDP/DNS over the copied E1000 queue in QEMU.
  Verify wire bytes with the isolated peer before and after a supervised restart.
- [x] Expose UDP send-to and receive-from through explicitly granted
  nonblocking sockets. Verify readiness and truncation through E1000.
- [ ] Integrate POSIX blocking/timeouts and wider application socket policy.
- [x] Run the single-interface DHCPv4 state machine in netd. Validate offers,
  publish address/prefix/gateway/DNS together, renew, rebind, and remove expired,
  NAKed or link-invalidated configurations.
- [x] Prefer archive-provided static IPv4 with gateway/DNS settings over
  automatic DHCPv4. Probe before activation and withdraw on conflict.
- [x] Install up to seven DHCP option 121 routes via connected gateways or
  directly on-link. Prefer the classless list over Router option 3, preserve it
  across same-server renewals that omit route options, and exercise direct
  delivery and route withdrawal on E1000.
- [x] Validate DNS fallback over TCP after a matched truncated UDP reply.
  Exercise loss of SYN, split TCP response framing and close through E1000.
- [x] Cache DNS NXDOMAIN and NODATA using the authority SOA lifetime and
  the existing eight-entry cache. Verify type scope, TTL expiry and a
  cached negative result through E1000.
- [x] Bound DNS resolution while waiting for ARP. Retry on a secondary DNS
  endpoint after primary UDP timeout, route loss, SERVFAIL or REFUSED.
  Verify fresh transaction matching and failover over E1000.
- [x] Probe each new DHCPv4 address before activation and announce it after
  the quiet interval. Decline an ARP conflict and verify reacquisition after
  the cooldown through the E1000 fixture.
- [x] Accept DHCPv4 replies forwarded by a relay. Verify leases from an
  off-link server, routed unicast renewal and relayed NAK over E1000.
- [x] Send INIT-REBOOT for a remembered address supplied at boot. Require a
  fresh matching ACK and ARP conflict checks before activating it. Fall
  back to discovery on NAK or retry exhaustion.
- [x] Store a MAC-scoped DHCP address hint on DunitFS after activation.
  Revalidate it on the next boot and clear it on conflict, expiry or NAK.
  Verify both boots against the same persistent volume.
- [ ] Integrate the resolver with lease changes, service entropy, and an
  application endpoint. Define admin/user configuration precedence.

Acceptance: DHCP loss/NAK/
renew/duplicates, DNS NXDOMAIN/malformed/cache/timeout and UDP overflow.

### N3 — TCP

- [x] Implement the reference TCPv4 connection with active/passive and close
  states, four-tuple, sequence, ACK, flag, checksum and window validation.
- [x] Add bounded SYN/data retries, RTT/RTO, cumulative ACKs and zero-window
  probes. Test sequence wrap, half-close and timeout.
- [x] Keep TCP alive while the receiver acknowledges zero-window probes.
  Resume queued bytes on a window update and keep unanswered probes bounded.
- [x] Verify challenge ACK for an in-window, non-exact TCP reset and delivery
  of a valid reset to native Rust and C socket waiters. Retire the failed
  transport while the application descriptor can still report its error.
- [x] Coalesce TCP retransmissions still waiting for ARP or TX capacity and
  retire obsolete pending segments before egress. Verify delayed ARP over E1000.
- [x] Start TCP retransmission timing and RTT sampling at transmit-backlog
  admission. Bound the separate wait for route resolution and TX capacity.
- [x] Renew the retry budget when a cumulative ACK advances through part
  of a TCP segment. Check that retransmission sends only its unacknowledged
  suffix and duplicate ACKs do not extend the timer.
- [x] Bound individual send/receive queues and reassemble out-of-order data
  within the receive window. ACK the missing prefix cumulatively and deliver
  buffered data and FIN only after their gaps close.
- [x] Add reference four-tuple demultiplexing, bounded listener/backlog
  admission, active ephemeral ports, stream readiness, fair polling and
  generation-checked retirement. Exercise two concurrent incoming flows and
  backlog refusal on the E1000 fixture.
- [x] Reuse the connection table and route selection in stock netd for
  explicitly granted outbound native TCP sockets. Verify the active path over
  E1000 and leave application listener admission open.
- [x] Implement TCP Reno congestion control (slow start, congestion avoidance,
  3-dupACK fast retransmit, NewReno fast recovery) with 16 KiB send/receive
  buffers and verify pipelined loss recovery over E1000.
- [x] Qualify ordinary multi-MiB bidirectional stock-netd echo and repeated
  native reconnect with fresh DNS and UDP, one bounded unanswered UDP
  request and successful recovery over reference E1000 and modern-only
  VirtIO PCI. The short isolated workload measured actual wire bytes and NIC
  counters; it is not the sustained flood, link-flap, or physical acceptance.
  [Normal reliability evidence](docs/verification/network-normal-reliability-2026-12-26.md)
- [ ] Define backlog/accept, ephemeral ports, SO_REUSEADDR/keepalive/TCP_NODELAY,
  quotas and rare-option boundaries.

Acceptance: multi-MiB streams under loss/reorder/duplicates, handshake/
zero-window/reset/simultaneous-close/TIME_WAIT/SYN exhaustion without leaks.

### N4 and N5 — native sockets and musl adaptation

The [approved application socket boundary](docs/network/application-sockets-proposal.md)
defines the initial outbound IPv4 scope. See
[native socket behavior](docs/network/application-sockets.md) for the verified slice.

- [x] Expose nonblocking IPv4 TCP/UDP descriptors to explicitly granted boot
  clients. Share native I/O, poll and wait-set across sockets, with bounded
  requests and receive credit.
- [x] Exercise native TCP partial I/O/EOF, UDP truncation/copyout retry,
  process isolation and old socket wakeup when netd retires its bridge.

- [ ] Define versioned native open/bind/connect/listen/accept/send/receive/send-to/
  receive-from/shutdown/options/resolver APIs with typed IPv4/IPv6 endpoints.
- [ ] Preserve partial I/O, EOF/reset/timeout/would-block/cancellation and common
  socket/IPC/timer/file readiness.
- [ ] Separate CONNECT/BIND_LOW_PORT/LISTEN/RAW/CONFIGURE_INTERFACE/OBSERVE_ALL rights.
- [ ] Bound per-process sockets/queued bytes/DNS/backlog, and define deterministic
  transfer/revocation and netd-restart errors.
- [x] Provide an opt-in static musl C adapter for nonblocking outbound IPv4
  TCP/UDP, endpoint and error queries, datagram truncation and mixed poll.
- [ ] Integrate socket translation into the libc fork and add blocking,
  listener, IPv6 and resolver operations as their native contracts mature.

Translate POSIX socket calls, sockaddr/options/flags/errors and getaddrinfo/
getnameinfo through native adapters, never Linux structs. Blocking/nonblocking
poll/pselect waits share native readiness; unsupported options return ENOPROTOOPT.
Acceptance: native Rust and static C echo/DNS/HTTP clients share conformance for
partial sends, close-during-wait, nonblocking connect, quotas, transfer, resolver
concurrency and service restart. N4 design can accompany N1–N3; freeze after
working semantics. N5 may use host reference mocks before native integration.

### N6 — TLS, HTTP and browser network service

- [x] Supply secure entropy (`GetRandom` kernel ChaCha20 CSPRNG with hardware/jitter seeding) and an updateable read-only certificate store (`DCRT` v1 with SHA-256 integrity, version rotation, and rollback).
- [x] Provide valid-boot-UTC realtime; missing boot UTC returns an error.
- [x] Implement RFC 8446 TLS 1.3 client verification (X25519, ChaCha20-Poly1305, AES-128-GCM, ECDSA P-256, RSA-PSS/PKCS1, X.509 SAN + boot-UTC expiry) verified against OpenSSL over E1000.
- [x] Implement bounded HTTP/1.1 redirects/chunking/content-length/compression/reuse over native TCP/DNS and verify on E1000; HTTP/2 follows validated TLS/TCP.
- [x] Isolate browser network origin/proxy/download policy, quotas/trust and bounded
  atomic cache/cookies in a sandboxed service with IPC/shared-buffer response bodies (`browser_netd` + `dunit_browser_net` `DNWC`/`DNCK`/`DBNT`).
- [x] Deny ambient sockets to renderers/content; browser UI (`gui_browser`) uses ordinary GUI rights and receives HTTPS bodies over shared frames.

Acceptance: deterministic local HTTPS/test-root fetch then GUI response viewer;
expired/wrong-host/invalid certificates, redirect loops, truncated framing,
decompression bombs, corrupt cache and network-service crash/restart. Full
HTML/CSS/JS engine is M10, not a prerequisite for netd.

### N7 — IPv6 and multiple interfaces

- [x] After IPv4, implement multicast/IPv6/ICMPv6/NDP/DAD/link-local/SLAAC/RA/DNS;
  add DHCPv6 only for demonstrated need.
- [x] Reuse socket/UDP/TCP with per-interface addresses/routes/DNS/metrics/failover.
- [x] Add Happy Eyeballs in resolver/client policy after dual-stack.

Acceptance: IPv4-only/IPv6-only/dual-stack use the same app APIs.

### Configuration, security and network acceptance

- [x] Ship versioned network config (`version = 1`), `/system/share/network/defaults.toml`, `/run/netd/staged.conf`, `/persist/config/network.conf`, and bounded `/var/lib/netd/last-good.conf` + `/var/log/netd/events.log` (`<= 4096 B`) with validation, staging, atomic swap, and rollback on invalid config.
- [x] Expose scoped non-ambient status/route/counter telemetry (`PROTO_STATUS` + `SCOPE_STATUS`), bounded ICMPv4/v6 ping (`PROTO_ICMP` + `SCOPE_PING`), and CLI diagnostics (`/app/dnet`: `status`, `route`, `ping`, `dns`, `connect`, `capture`, `validate`) with default raw/low-port/status denial.
- [x] Fuzz all wire/control/protocol parsers deterministically (`net-core` 4,000-round wire/control fuzzer + `tools/fuzz_net_parsers.py` 2,500-round overflow-checked host harness over `dunit_socket_abi`, `http-core`, `tls-core`, `cert-store`, `browser-net`).
- [x] Verify the M8 acceptance suite on all six QEMU Ethernet models under
  OVMF. It covers config rollback, privilege isolation, `dnet` ICMPv4/v6 ping,
  packet impairment, TLS 1.3, a 24-cycle connect-close/DNS soak, and `netd`
  restart with active stream/listener `EPIPE` recovery.
  [Acceptance matrix](docs/network/native-packet-queue.md#wire-verification)

Proposed paths: `/system/share/network/defaults.toml`,
`/system/services/netd.toml`, `/users/<uid>/config/network`, bounded
`/var/{lib,log}/netd`, volatile `/run/netd`. Versioned configuration validates,
stages and applies atomically with rollback. Status reports links/addresses/
routes/DNS/counters without exposing other traffic; tools provide status/route/
ping/DNS/connect and privileged bounded capture. Deny raw/interface/low-port
privileges by default; manifests request scopes. Bound packets/fragments/socket
buffers/DNS/TCP states/logs and fuzz every parser. Firewall/VPN needs later
routing hooks/key storage and separate acceptance.

Order N0→N1→N2→N3→N4→N5→N6→N7. Matrix through the harness uses an isolated
network, deterministic local servers, loss/reorder/duplication/corruption/latency,
malformed corpus/fuzz, netd/NIC restart with active sockets, Rust/C parity,
HTTPS/test-root/GUI response and connect-close/DNS/retry leak soak. Optional
public-Internet release smoke does not replace CI. Networking v1 closes only
when E1000 real I/O, DHCP/DNS/TCP, both app APIs, sandboxed HTTPS and restart/
malformed-traffic containment all work; only permitted config/state survives reboot.

### Managed Wi-Fi

- [x] Implement the first 802.11 station profile with scan-frame parsing,
  Open and WPA2-Personal association, CCMP, GTK rekey and Ethernet framing.
  Verify station state and wire bytes with host fixtures.
- [x] Inventory the ThinkPad X390 and MSI Modern 15 wireless targets.
  Check the Intel CSR identity and candidate firmware layout from the boot
  archive. Add native `nmcli` status over the existing scoped `netd` service.
- [x] Implement the opt-in Intel Gen2 API 77 firmware boot probe with
  context DMA, bounded ALIVE receive and verified DMA retirement.
  [Firmware probe](docs/network/wifi-station.md#intel-gen2-firmware-probe)
- [x] Implement the Gen2 command exchange through `INIT_COMPLETE` and
  `NVM_GET_INFO`. Read the factory MAC from CSR and verify command/RX DMA
  ordering in the host model. [Initialization](kernel/src/drivers/wifi/gen2_init.rs)
- [x] Implement a one-shot passive 2.4/5 GHz UMAC diagnostic for AX200 and
  AX201 Qu/QuZ. Validate the firmware regulatory profile, RX MPDUs and
  scan completion in the DMA model. Preserve the original NVM/MCC slots
  for sparse 5 GHz channel filtering; no active scan or 6 GHz.
  [Passive scan](docs/network/wifi-station.md#passive-scan)
- [x] Recycle Gen2 RFH buffers across ring wrap and share the TFH descriptor
  encoder with the command queue. Exercise sustained exchanges and deadlines
  in the DMA model. Bound post-ACK firmware notification waits and fence
  unresolved scan UIDs until device stop. Expose the negotiated AID during
  WPA2 setup in `wifi-core`.
  [DMA ring reuse](docs/network/wifi-station.md#dma-ring-reuse)
- [x] Inventory exact Realtek, Qualcomm/Atheros and MediaTek PCI candidates
  from upstream tables, without selecting firmware or claiming a transport.
  [PCI inventory](docs/network/wifi-station.md#pci-inventory-beyond-intel)
- [x] Observe exact Intel station command/notification version metadata without
  selecting unqualified association or TX bodies. Missing, unknown and duplicate
  witnesses are explicit; existing passive scan gate remains unchanged.
  Record only the narrow wide PHY v4/single-LMAC/RLC v2 layout tuple; no
  command body or hardware operation is enabled.
  [Metadata witnesses](docs/network/wifi-station.md#station-command-metadata-witnesses)
- [ ] Capture ALIVE, NVM, scan results and teardown on the physical AX200
  and AX201 Qu/QuZ. Add the 802.11 data TX queue, firmware association
  contexts and a managed radio queue for `netd` with MPDU and TX completion
  records. Supply station link state to the IP stack after the data port
  opens. Bring up separate Intel 9000, Intel Gen3 and MT7921 boot and MAC/PHY
  transport.
- [ ] Qualify WPA2 connection and recovery on the named laptops. Add WPA3,
  enterprise EAP, PMF, roaming and modern PHY modes.
  [Implementation and adapter matrix](docs/network/wifi-station.md)

### Other platform services and packages

- [x] Discover Intel HDA codecs and play bounded PCM through DMA. Confirmed an
  audible test tone on the ThinkPad X390 with Realtek ALC257.
  [Hardware record](docs/architecture/bare-metal-io.md#intel-hda-playback)
- [x] Stream one PCM output and play WAV, MP3, FLAC and Ogg Vorbis from DWM
  Terminal. [Playback and verification](docs/architecture/audio.md)
- [x] Qualify reference HDA PCM playback ownership under QEMU: actual
  controller reset, BME-off and full ring/position/BDL pointer clear/readback
  before DMA memory reclaim. Two native stereo tone scenarios and bounded
  multi-wrap stream verify independent WAV bytes. See
  [HDA ownership verification](docs/verification/hda-ownership-2026-12-26.md).
  The QEMU timer-driven codec may drop an actual full internal staging buffer;
  paired DMA/codec traces and exact sample accounting are documented in
  [timer diagnosis](docs/verification/hda-qemu-timer-diagnosis-2026-12-26.md),
  not treated as a full PCM pass on every configuration.
- [ ] Provide capture, userspace mixing and per-app stream permissions.
- [x] Bind one directly attached xHCI boot keyboard at startup and verify
  input with i8042 disabled in QEMU. [USB keyboard contract](tools/usb_keyboard_markers.json)
- [x] Select the keyboard and pointer interfaces on one directly attached HID
  device. Host tests exercise descriptor selection and the two endpoint contexts.
- [ ] Complete xHCI enumeration beyond direct-root-port HID, USB mass storage
  and hotplug. Qualify standalone and composite devices on the reference PC.
- [ ] Add modern VirtIO block/net and interrupt-driven transport with I/O/reset/feature tests.
- [x] Implement reboot/poweroff.
- [ ] Add ACPI battery/thermal/suspend/resume.
- [ ] Publish one reference PC and tested QEMU devices before broader driver tiers.
  The [bare-metal roadmap](DUNIT_OS_BARE_METAL_ROADMAP.md) defines physical
  qualification for the reference PC.

PCI discovery alone is not working device support.

- [ ] Define native signed bundles shared by Rust/C and Minimal/DWM, built
  reproducibly from SDK/app manifests.
- [ ] Specify ID/version/architecture/minimum ABI, executables/resources/services/
  GUI version, bounded dependencies and requested capabilities.
- [ ] Record data/config/cache ownership, hashes/signatures and publisher/trust.
- [ ] Support offline local packages first, validate before writes and perform
  stage→verify→activate→rollback with a persistent local database.
- [ ] Make install/update/remove interruption-safe and preserve user data on uninstall.
- [ ] Add online repositories after storage/network/TLS/time/trust/key rotation.
- [ ] Reject incompatible ABI or missing authority before activation.
- [ ] Keep maintainer scripts free of ambient privileges; do not use Linux package
  formats as the platform compatibility strategy.

All platform services need real I/O, denial and recovery acceptance.

## M9 — useful SDK applications

- [x] Build rock: a nano-level editor with open/edit/save, cursor/selection, search/
  replace, undo/redo and status/shortcuts; TUI first, then GUI on the same buffer.
- [x] Provide a GUI text editor.
- [x] Provide an SDK image viewer with Files integration, zoom/fit, shared BMP then
  PNG/JPEG decoders; replace raw bmp_viewer in the DWM desktop profile after parity.
- [x] Provide a read-only text/Markdown viewer with shared typography.
- [x] Implement existing GUI configuration/themes/Lua/SVG/SDK transfers.
- [ ] Continue application usability and remaining migration as separate work.

Depends on M7 widgets/themes/tools/C SDK and M6 on-device TCC/file/spawn.
Acceptance: cargo dunit build/run, standard SDK controls without custom duplicate
paint/hit-test, keyboard navigation/mnemonics, function markers and both-theme
visual goldens. Rock edit→save→reread matches a hash; image viewer opens known
dimensions. Replace raw bmp_viewer only after parity. Close the rock→save C source
→TCC compile/link→native launch cycle entirely within QEMU, including an actual
C GUI window. At least rock, editor and image viewer must be usable; do not expand
the app list indefinitely.

## M10 — browser

- [ ] Choose browser scope/engine with the human: a minimal HTTPS text/simplified-
  HTML viewer without JS, an existing lightweight engine port, or a new engine.
- [ ] Define acceptance for that choice before committing to HTML/CSS/JS scope.
  Do not preselect NetSurf; porting/writing an engine has substantial dependency,
  security and artifact-size costs.

Requires M7, M8 netd/TCP/DNS/TLS/sandboxed network service, secure entropy/trust/
valid clock, text shaping/kerning/wrapping/complex scripts and PNG/JPEG/GIF/WebP
codecs. HTML parsing, CSS cascade/layout and JS are separate substantial work.
Acceptance of the first slice: local HTTPS/test-root page loaded through sandboxed
service and displayed through normal GUI surfaces, with parser fuzzing and crash/
privilege containment. Engine scope cannot block network/SDK delivery.

## Images, release and remaining engineering work

Minimal and DWM share kernel/ABI/package formats and differ by manifests.
Minimal contains init, recovery console/storage/fs tools and optional network
diagnostics; DWM adds compositor/runtime/desktop/apps/fonts/themes. Live adds
installer/recovery payload; installed profiles ultimately use persistent root.
Current editions and build composition are documented in [image builds](docs/build-images.md).
Sysroots/images rebuild from pinned compiler/fork/ABI sources, not opaque blobs.
Reproducible releases, provenance/license metadata, ABI cadence, compatibility
and upgrade rollback remain release goals.

- [x] Share Minimal/DWM kernel, ABI and image-composition manifests.
- [x] Remove raw VFS backend/global-path/task-reference escapes in OP1–OP3 and
  centralize protocol definitions.
- [x] Remove fake kernel package/thread/device/proc backends, duplicate asset reads
  and the unused bootloader crate; consolidate English manuals and review findings.
- [x] Remove unbuilt Multiboot entry/linker files and the broken GRUB image target.
- [x] Retire initial duplicate kernel test models and bootimage runner; test the
  real heap and ELF parser, including growth rollback and malformed headers.
- [x] Preserve exact asset/overlay bytes when packaging ELF data; strip only
  declared applications and system tools.
- [x] Fix bounded asset reads, Unicode strings, malformed padding/weighted grow and
  invalid subtree translation; verify host and native behavior.
- [x] Check the kernel and all full-profile Rust apps against a zero-warning budget;
  use Makefile's compiler/app list and reject budget increases through `--update`.
- [ ] Split oversized kernel/syscall/process/compositor modules by responsibility.
- [ ] Finish safe ownership/locking and a recovery-console-only Terminal path.
- [ ] Extend warning coverage to unpackaged Rust crates and C code.
- [ ] Version remaining configuration/filesystem/release contracts.
- [ ] Add structured log levels and bounded persistent logs.
- [ ] Provide GDB stub, tracing/profiling/crash dumps.
- [ ] Add accessibility/shaping/IME/localization.
- [ ] Add swap after robust VM/storage, and GPU after measured software limits.

Must-have release foundations are truthful contracts, runtime isolation/events,
GUI composition/parity, recoverable disk-root/init and persistence. SDK/native
static portability are the next application layer; networking/apps/browser,
advanced hardware, signals/fork/dynamic tier and GPU are separately gated.
Avoid simultaneous scope expansion or temporary ABI freeze. Protect against
lock/IRQ races, shared-buffer leaks, filesystem corruption, premature protocol
freeze, hidden Linux assumptions and wrong-disk installation with vertical slices,
capability bounds, conformance/fault tests and explicit device authorization.

Dependency path: M0→M1 and M2→M3→M4; M5 supplies durable M4/M6 userspace;
M1→M6; M4/M6→M7; M7→M8 and M9; M7/M8 plus text/codecs→M10.
Protocol/layout/source audits and storage design can proceed independently,
but integration waits for approved object/ABI contracts. OP0–OP9 is the independent
SMP/performance track; AP dispatch waits for its safety gates. A reliable first
UP software-composited installed desktop need not wait for SMP/GPU/dynamic/Wi-Fi
or a full browser.
