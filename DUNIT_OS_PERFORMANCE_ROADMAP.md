# Dunit OS performance and SMP roadmap

Updated 9 December 2026. OP0 through OP7 have met their software acceptance
criteria on the reference platform.
The [technical roadmap](DUNIT_OS_TECHNICAL_ROADMAP.md) owns the OS feature
milestones. The [platform roadmap](DUNIT_OS_PLATFORM_ROADMAP.md) owns feature
delivery for storage and graphics. The
[bare-metal roadmap](DUNIT_OS_BARE_METAL_ROADMAP.md) owns physical qualification.
Implementation details and evidence are in [SMP](docs/performance/smp.md),
[measurements](docs/performance/measurements.md) and
[GUI performance](docs/performance/gui-performance.md).

## Goal and current limits

Reduce useful-work time, input latency and frame-time variation; improve
throughput with more CPUs at identical workload and image quality. First targets
are 1/2/4/8 vCPUs, desktop/text/scrolling/IPC/files and Rust/C CPU workers. Add a
fixed software-rendered game benchmark in the final matrix. Include Minecraft
only after a reproducible build and scene exist. Measure the software and
VirtIO-GPU 2D display paths separately. NUMA, CPU hotplug and hard real-time
guarantees are outside this first pass.

The pre-dispatch QEMU matrix verifies startup on up to eight guest CPUs. After
boot-only probes finish, the application scheduler enables AP dispatch and
reports `[SMP-DISPATCH] dispatch_cpus=`. The OP4 KVM workload matrix passed on
1, 2, 4 and 8 vCPUs. The pinned 1080p desktop reference passed its input
and cadence budgets. The tested q35 configuration uses validated HPET with a
10 ns counter step and PIT fallback. The BSP uses 100 Hz PIT events with a one-shot LAPIC
watchdog. APs use calibrated local APIC timers while dispatching. Report
counter resolution, wakeup delay, guest publication latency and physical
scanout as distinct measurements.

| Stage | Status | Evidence or remaining acceptance |
| --- | --- | --- |
| OP0 | Complete | [Reproducible runner and calibrated KVM scenes](docs/performance/measurements.md#9-december-2026-reference-measurements) |
| OP1 | Complete | [Entry and execution ownership](docs/performance/op3-verification.md), [idle and deadline checks](docs/performance/scheduler-profile.md#idle-and-deadline-checks) |
| OP2 | Complete | [Absolute deadlines on BIOS/UEFI, xAPIC and x2APIC, HPET/PIT and masked IRQ0](docs/performance/op2.md#absolute-deadline-checks) |
| OP3 | Complete | [Verification report](docs/performance/op3-verification.md) |
| OP4 | Complete | [Concurrent dispatch verification](docs/performance/smp.md#op4-verification) |
| OP5 | Complete | [Scheduler and loaded GUI verification](docs/performance/scheduler-profile.md#loaded-gui-acceptance) |
| OP6 | Complete | [Input, IPC and frame verification](docs/performance/op6.md) |
| OP7 | Complete | [Software rendering and native raster verification](docs/performance/op7.md) |
| OP8 | Partial | [Contiguous EOF writes](docs/performance/op8.md#contiguous-eof-write-on-file-growth), [ATA cache control](docs/performance/op8.md#ahci-write-cache-control-on-btrfs), remaining AHCI small-write and shrink latency |
| OP9 | Partial | [CPU controls](docs/performance/op9-cpu.md#9-december-2026-tcg-and-production-controls), [two-client latency and compositor work gates passed](docs/performance/measurements.md#first-frame-work-and-exact-compositing), remaining storage gate in OP8 |

A completed subtask below is a narrow implementation with evidence. It does
not imply acceptance of its whole stage. `[x]` marks that completed subtask;
`[ ]` marks work or acceptance that remains open.

## 17 November checkpoint

`e74aebc` added the post-cleanup exit-publication fence while OP3 was in progress.
The parallel SDK track (`c08a900`) adds owning threads/mutex/condition APIs, and
the networking track (`80c53ef`) proves private E1000 PHY-loopback DMA. These
changes do not enable AP application dispatch or establish performance scaling.
[Integrated receipts](docs/verification/multitrack-2026-11-17.json) record native
SDK on four CPUs, E1000 boot on one, strict resources/SDK on eight, thread faults
on four and GUI on eight, with separate image hashes and repaired attempts.
The next parallel slice adds [interruptible syscall return boundaries](docs/performance/irq-progress.md)
and a generation-tracked ordinary reschedule IPI. Native 2/4/8-vCPU TCG checks
verify PIT/IPI delivery inside a syscall, IRQ-safe-lock exclusion, post-HAL
acknowledgement and userspace GPR/SIMD/TLS preservation. This is a progress
prerequisite, not remote cancellation or AP application scheduling. The network
track also verifies private external INTx packet exchange; SDK distribution
checks include offline relocated application builds. [Follow-up receipts](docs/verification/multitrack-progress-2026-11-17.json)
separate these results and the SDK native acceptance.
The [OP3 verification report](docs/performance/op3-verification.md) records the
later closure of the remote stop, IRQ-off and final-reader checks.

## Measurement contract

Record commit, source/image hashes, toolchain/profile, image, QEMU version and
command, explicit accelerator, CPU model/topology, RAM, resolution/effects,
scene/seed, workers, host CPU/quota and correctness assertions. Distinguish
requested, emulated, kernel-online and dispatch CPU counts. KVM and TCG are
separate series; do not compare with acceleration set to `auto`.

Measure wall time, CPU time, ready-queue/IPC/FrameDone waits, input→processing→
publication, frame distributions, p50/p95/p99, missed deadlines, queue high-water
and loss, copied bytes/pixels, allocations, cache hit rate and RSS. Nested elapsed
stages are not independent CPU costs. Mark unavailable metrics unmeasured.
Use warmup and at least five measured repeats, retain raw results and quantify
noise. Use per-event samples across repeated boots for tail budgets, recording
sample count, percentile method and timer resolution. Increase sampling when
the observed spread makes a threshold inconclusive. Aggregate opt-in profiling,
measure its overhead and avoid per-event serial output in hot paths.

For fixed work use `S(N)=T(1)/T(N)` and `E(N)=S(N)/N`; report throughput of N
independent jobs separately. TCG establishes correctness/fallback; scaling
claims require KVM or hardware with enough host cores.

The proposed OP0 reference is a fixed KVM platform at 1920×1080 and 60 Hz with
a 16.67 ms frame deadline, p95 input→publication ≤33 ms and p99 ≤50 ms during
normal UI plus CPU load. On four vCPUs, the OP5 fixture met the latency targets
from QMP input through acknowledged publication and recorded compositor work
below 16.67 ms per frame. Freeze the scene, record delivered frame cadence and
agree on the allowed missed-deadline fraction before making these general
regression gates. Games, blur and larger resolutions need separate budgets. The
provisional fixed-work speedup targets are ≥1.5× on two vCPUs and ≥2.5× on four
with enough parallel work. Report eight-vCPU results and independent job
throughput separately.

## OP0 — reproducible baseline and instrumentation

- [x] Record GUI wheel/short-field/long-field/selection-drag/wheel-burst benchmarks.
- [x] Run equal-work CPU/pthread workers on 1/2/4/8 CPUs with checked data/checksums.
- [x] Measure allocator and MemFS I/O workloads.
- [x] Retain metadata/JSON provenance and distinguish PIT, host-wall and unmeasured metrics.
- [x] Record checked queue/dispatch before/after series.
- [x] Run native two-process IPC ping-pong with warmup and five 1,000-round-trip trials.
- [x] Record the loaded 1080p single-client scene on four KVM vCPUs and the
  fixed software game scene on one and four KVM vCPUs.
  [Loaded desktop](docs/performance/scheduler-profile.md#loaded-gui-acceptance),
  [fixed raster scene](docs/performance/op7.md#fixed-game-and-native-raster-workers).
- [x] Capture one-image guest boot series for the existing OP0 input and
  fixed-work workloads. Validate the image, markers, platform and CPU topology
  across boots and retain each run with between-boot dispersion.
  [Reproduction](docs/performance/measurements.md#reproduction)
- [x] Freeze cold startup, settled idle and a three-window drag at 1080p for
  OP9. Record the fixed input, display backend and exact visible movement.
  [DWM cadence reference](docs/performance/measurements.md#dwm-cadence-on-kvm)
- [x] Compose `tools/performance_baseline.py` and the existing workload
  wrappers in one entry point. Verify image identity, profiles, marker
  outcomes, guest CPU counts and host affinity. Repeat the frozen 1080p
  scenes and use the observed spread to establish their KVM budgets.
  [Reference runner](docs/performance/measurements.md#integrated-op0-and-op9-reference)
- [x] Retain pipeline, cadence, scheduler and RSS evidence for the reference
  scenes. Measure input through numbered FrameDone acknowledgements and
  compare profiling on and off in alternating boots with one ISO. Keep
  the raw samples, stage distributions and measurement limits.
  [Loaded input profile](docs/performance/measurements.md#loaded-input-and-profiling)

## OP1 — shared-state audit and CPU-local entry

- [x] Inventory shared state, locks and resource lifetimes.
- [x] Make PID, syscall scratch, stacks/escape pointers, scheduling flags and FPU
  pointers CPU-local.
- [x] Use private GDT/TSS/IST/AP stacks and check FS/TLS/SWAPGS/syscall/IRQ/
  exception/return paths.
- [x] Bind guards to their CPU and enforce the correct Sync bound.
- [x] Scope public/private task access and defer fd notifications after locks.
- [x] Copy HAL context, own dispatch resources and pin registry/task lookups with
  identity revalidation and retirement outside guards.
- [x] Verify remote execution and cancellation through HAL handback and final
  task publication. Check nested interrupt/syscall entry, preserved user
  state, preemption and the idle/wake handoff.
  [OP3 entry and lifecycle checks](docs/performance/op3-verification.md),
  [OP4 dispatch checks](docs/performance/smp.md#op4-verification),
  [OP5 idle checks](docs/performance/scheduler-profile.md#idle-and-deadline-checks).

A task pin keeps storage alive; it does not grant Running ownership or permit
execution of a retired frame.

Acceptance: explicit owners/invariants, green UP regressions and no shared
writable entry scratch/stacks, then closure of all ownership gates before AP
application execution. An audit alone does not fix its listed races.

## OP2 — AP boot, APIC, IPIs and clocks

- [x] Complete Limine MP handshake and AP-local GS/GDT/TSS/IST/IDT/syscall MSR
  and x87/SSE setup.
- [x] Separate logical CPU indices from hardware APIC IDs.
- [x] Verify xAPIC/IPI round trips, EOI/spurious handling, BSP PIC routing and
  PIT-calibrated local timer probes.
- [x] Boot BIOS with 1/2/4/8 CPUs and UEFI with four CPUs under TCG.
- [x] Park APs after probes without perpetual timer wakeups.
- [x] Validate global HPET ACPI/checksum/64-bit width/progress, including IRQ-off
  and AP brackets, without assuming synchronized cross-CPU TSC.
- [x] Verify PIT fallback and separate clock/event metadata.
- [x] Exercise AP timer, IPI and dispatch behavior on 1/2/4/8 KVM vCPUs in
  the [OP4 workload matrix](docs/performance/smp.md#op4-verification).
- [x] Specify the deadline/event policy for BSP and APs. Record granularity,
  deadline overshoot, missed wakes and idle interrupt counts under load and
  with HPET disabled. Use the clock and scheduler suites to check timers,
  remote wakeups and the fallback on BIOS and UEFI. The
  [OP2 KVM report](docs/performance/op2.md) records all eight configurations.
- [x] Verify xAPIC and x2APIC on BIOS and UEFI in KVM, including AP/EOI/IPI
  round trips, HPET, PIT and the BSP LAPIC watchdog with IRQ0 masked.
  [Native results and calibration limit](docs/performance/op2.md#9-december-2026-kvm-results).
  The [bare-metal roadmap](DUNIT_OS_BARE_METAL_ROADMAP.md) tracks physical CPU
  and firmware evidence.

Acceptance: AP boot/park and work/timer/IPI checks on each supported platform,
with clock/event limits stated. This stage does not establish an SMP scheduler.

## OP3 — memory, ownership and synchronization

- [x] VFS operation-local paths, both rename endpoints, owning locked backends,
  scoped VFS access and final-close lifetimes; raw backend pointers removed.
- [x] Detached fd/VM/capability cleanup batches, fd inheritance rollback and owning
  snapshots. Kill closes fd/pipe resources before wait; releases occur outside
  lifecycle mutation.
- [x] Queue→task-table lock edge removed; generation-safe validation/requeue and
  bounded allocation-free dispatch traversal. Current/explicit-PID access and
  fd rescans use non-escaping scopes, including errors.
- [x] Arc-owned stack/FPU/locked address space, copied HAL input, active-root pins,
  canonical kernel-half refresh and caller PID/CR3/stack restoration on errors.
- [x] Wake callbacks outside wait-queue locks; generation cutoff, scheduler admission
  after task borrow and futex lookup/mapping validation before queue acquisition.
  Futex compare/register stays atomic; clear-child-tid uses Release.
- [x] PMM leaf-lock transactions for allocation/contiguous/free/accounting, one boot
  bitmap handoff, host mixed-transaction stress and BSP/AP probes on 1/4/8 CPUs.
- [x] Registry/task locks and pins across lookup, TLS/join/reap/kill, preemption and
  futex, with post-lock identity validation and no mutex held through HAL/IRET.
- [x] Notification checkpoints and park identity for IPC/pipe/poll/wait-set producer
  gaps; delayed wake cannot affect a later park. Locked IPC FIFO, notifications
  after guards and atomic handle insertion/message publication.
- [x] Acknowledged TLB invalidation: active roots, generation/ack, lock-free NMI
  receiver, user unmap/protect and kernel alias reuse. Address-space mapping pins
  protect validation through copying; atomic PTE operations avoid mutable whole
  page-table references. Isolated AP retarget/reentry/reclaim and dropped-ack
  refusal are tested.
- [x] Locked PTY table, owning endpoint snapshots for I/O/ioctl/readiness, attachment
  identity across final-drop/reattach, notifications and last endpoint/file
  owners retired after task scopes on close/dup/install/bind/error paths.
- [x] Global VMM ownership: atomic boot metadata, locked MMIO extent/kernel-table
  publication and scoped owning address-space access. The old VMM getter was
  removed by the acknowledged-TLB work; active-root mutation helpers are boot-smoke-only.
- [x] Console/scrollback ownership ends at each output, cursor, theme or scroll
  operation; shell/exec retains only a handle. Foreground selection, stdin owner,
  supplied bytes and readiness share one lock; partial reads retain ownership,
  competing requests cannot steal a line and wake callbacks run after unlock.
  Host concurrency and native interactive/interrupt/re-exec regressions cover this scope.
- [x] Observe foreground Ready/Blocked retry states under one registry guard;
  IRQ wakeups cannot fall between separate queries and reject a waiting exec.
- [x] Serialize display leases, scanout geometry, pixel writes and modesets under
  one device lock. Console rendering uses current pitch and bounded row/glyph
  scopes; kernel-shell rendering keeps IRQs enabled. Repeated display acquisition
  retains ownership until the last handle closes. The backend owns its boot-lifetime
  VRAM mapping; rejected modes restore registers or quarantine scanout after failed
  rollback. Host contention/fault injection and native lease/GUI modeset checks cover
  the current Limine/Bochs path.
- [x] Serialize input-master leases and pointer facts/queue under one IRQ-safe
  lock. Repeated acquisition retains unread events until final close; exit/kill
  retires all leases. Task-scoped generation validation, a prior user mapping pin
  and bounded copying prevent stale reads from draining a later session or
  acquiring VM/task locks under input. Host contention and native pointer/GUI
  regressions cover the current mechanism without changing input ABI or policy.
- [x] Lock block/device registries, publish nodes and invoke I/O after unlocking;
  serialize PCI address/data pairs and preserve W1C status during BAR probes.
  Publish immutable initrd contents once and remove unused userspace input drivers.
- [x] Take AHCI/VirtIO offline after uncertain completion; retain DMA backing and
  reject retries. AHCI initialization frees pages only after observed CR/FR stop;
  VirtIO observes reset, owns contiguous queues and validates completion identity.
  Host failure tests and native install/fsck/stop-start persistence cover these slices.
- [x] Inject AHCI delayed/late CI completion and active-command task-file errors
  in host tests; verify no retry rewrites backing or releases live DMA pages.
  VirtIO read-only negotiation and invalid-queue/OOM failure paths are also covered.

Implementation history, lock order and native test results are in the
[OP3 verification report](docs/performance/op3-verification.md).

### Safety gates

- [x] Bound end-to-end IRQ-off syscall/frame-present work and complete remaining
  driver/heap edges. The assembly probe measured the fixed entry/return paths.
  A full 1920×1080 present recorded zero Rust IRQ guards and IF enabled at
  all 2,160 staging chunks. PIT progressed under heap guards. NIC ring
  processing and USB polling run at interruptible boundaries.
- [x] Verify stop acknowledgement and deferred group finalization. The native
  execution matrix stops live AP siblings and cancels a sibling parked in
  `Sleep`, covering joinable and detached records. Waitable exit follows the
  final HAL handback and cleanup. The syscall probe rejects nested entry
  while an outer HAL frame is active and verifies the outer user's state.
- [x] Complete lock ranking/reentry for registry/task, VFS/task snapshots, waits,
  IPC/handles, heap/PMM/VMM and devices. Idle releases its queue locks before
  sleeping and the TLB receiver acknowledges without sender locks. User fault
  and IPI policy run with IF enabled. The lock order and 2/4/8-vCPU KVM results
  are in the verification report.
- [x] Verify software retirement order and final-reader lifetime. The heap
  requests and returns backing outside the free-list lock, and the bitmap
  lock is a leaf. Handle, mapping and device teardown release detached shared
  backing after their guards or acknowledged translation/device retirement.
  Host checks cover allocation rollback and last references. On 4-vCPU KVM
  VirtIO-GPU pins the active frame past userspace unmap/close and returns
  backing to PMM after the display lease retires scanout.
- [x] Verify remote CPL3/shared-VM/W^X faults, concurrent exit, migration and
  frame reclaim in the pre-dispatch matrix. `tools/test_execution_native.py`
  on 2/4/8 KVM CPUs runs simultaneous BSP/AP group exits, live NX revocation,
  16 migrations, and delivery retry. `tools/test_tlb.py` injects a missing
  acknowledgement and verifies reclaim refusal.
- [x] Verify software-side AHCI/VirtIO recovery and final DMA retirement.
  Host fault injection covers timeout, late completion, confirmed engine
  stop/reset and quarantine when the controller cannot confirm quiescence.
  QEMU runs install, rollback and filesystem verification on both controllers.
  Physical-controller validation is tracked in the
  [bare-metal roadmap](DUNIT_OS_BARE_METAL_ROADMAP.md).

Acceptance requires no stale mappings, double frees, deadlocks or capability
leaks in the software matrix. The 2/4/8-vCPU KVM matrix passed before OP4 enabled
general AP userspace dispatch.

## OP4 — concurrent process/thread scheduling

- [x] Prepare exclusive CPU/generation/task execution reservations: enter Running
  before HAL and forbid readmission until return/cleanup handoff finishes.
- [x] Check retirement across owner/thread groups; pass actual-lease host stress
  and native UP regressions.
- [x] Enable AP application dispatch only after every OP3 safety gate passes,
  retaining the exclusive Ready→Running(cpu) claim. The 4-vCPU KVM terminal
  suite passed with four dispatch CPUs and one shared ready queue.
- [x] Add remote cancellation and stop acknowledgements for concurrent executors.
- [x] Implement remote wakeup/reschedule IPIs and race-safe block/wake/deadlines.
- [x] Provide CPU-local idle and preserve GPR/FPU/TLS across preemption/migration.
- [x] Demonstrate checked useful application overlap on different CPUs.

One ready queue is acceptable for the first correct scheduler; a kernel-wide
lock serializing all syscalls/runtime is not the performance goal.

Acceptance: workers/pthreads overlap on different CPUs and produce checked useful
results. On 1/2/4/8 CPUs stress shared memory, mutex/condvar/futex, IPC,
join/detach, kill/exit and FPU/TLS. Show KVM scaling against one CPU separately.
All four topologies passed. The two-worker benchmark and migration counts are in
the [OP4 verification](docs/performance/smp.md#op4-verification).

## OP5 — scheduler scaling and predictable latency

- [x] Profile contention/migration/cache locality before choosing per-CPU ready
  queues, remote enqueue and bounded balancing.
- [x] Add CPU accounting and wakeup→run latency measurement.
  [Per-CPU KVM profile](docs/performance/scheduler-profile.md).
- [x] Shorten non-preemptible/IRQ-off sections.
  The idle return avoids an IRQ-masked epilogue when entered with IF set.
- [x] Provide interactive policy without starving background jobs.
- [x] Add idle/deadline/tickless work after timer correctness.
  APs stop their tick in idle and deadline polling skips future waits.

Acceptance covers the loaded reference GUI scene, starvation/lost-wakeup and
idle checks, plus profiling to establish whether the shared queue limits scaling.
The reference 1920×1080 GUI scene passed all five KVM runs with six CPU-bound
workers. The terminal idle test, the 1/2/4/8-vCPU regressions and the queue
profile passed. See [OP5 verification](docs/performance/scheduler-profile.md).

## OP6 — input, IPC and SDK latency

- [x] Wake an idle desktop frame for a visible window's accepted commit once the last
  presenting frame's interval has elapsed. Retain FrameDone after composition
  and record [the TCG comparison](docs/performance/idle-commit-wake-2026-11-21.json).
- [x] Measure queue→scheduling→IPC→client update/render→commit/composition,
  queue depth and burst recovery. [KVM pipeline profile](docs/performance/op6.md).
- [x] Remove unnecessary wakes/copies/syscalls and batch bounded updates while
  preserving key/button ordering, wheel detents, LOST_BEFORE recovery, cursor
  modes and transfers. [IPC wake selection and SDK batches](docs/performance/op6.md).
- [x] If FrameDone is a limit, define bounded frames in flight, backpressure and
  resize cancellation; published buffers remain immutable until final release.
  [Frame backpressure and resize verification](docs/performance/op6.md#frame-backpressure-and-resize).

Acceptance: p95/p99 and backlog improve on UP and SMP while exact text, selection,
undo, transfers, cursor lock, resize and frame completion remain correct.
The paired 1/4-vCPU KVM runs passed, with typing stream p95/p99 down to
229–248 ms from 732–751 ms and SDK input depth down to 16–17 from 39.
Public protocol changes require an approved contract first.

## OP7 — software rendering and parallel SDK work

- [x] Move per-frame damage traces behind opt-in diagnostics. Keep aggregate
  partial-present and copied-texture counters, and verify the exact-pixel
  fixture with traces enabled. [TCG comparison](docs/performance/damage-trace-2026-11-21.json)
- [x] Clip glyphs once per blit and draw visible rows directly. Fill opaque
  spans in bulk and verify coverage, color and stride against scalar pixels.
  Retain host render and TCG continuous-input measurements in
  [the surface blit comparison](docs/performance/surface-blit-2026-11-21.json).
- [x] Reuse ASCII glyph advances inside text layout and build unwrapped caret
  stops without a temporary cluster list. Verify Unicode and password geometry
  and retain [render and TCG measurements](docs/performance/visual-lines-2026-11-21.json).
- [x] Retain prepared input geometry across caret, selection and scroll frames
  with unchanged line layout. Verify exact pixels and hit positions, and track
  [long-selection rendering and native input checks](docs/performance/prepared-input-2026-11-21.json).
- [x] Share caret stops for unchanged logical lines before a multiline edit.
  Verify wrapped, Unicode and masked geometry against full layout, and retain
  [host and TCG typing measurements](docs/performance/line-prefix-2026-11-21.json).
- [x] Bound text input painting by the active damage clip. Compare cropped
  output against full painting and retain [narrow damage timings](docs/performance/text-damage-2026-11-21.json).
- [x] Paint horizontally clipped labels without building a glyph run. Skip
  clipped ink while preserving overhang and advances.
  [Prepared scene and label measurements](docs/performance/label-clip-2026-11-21.json)
- [x] Profile damage/occlusion, layout/diff, glyph/text caches, SVG/icons,
  ARGB/blur and memory bandwidth. [Host raster profile](docs/performance/op7.md#raster-and-damage-profile).
- [x] Remove repeated layout/allocations/repaints with proven pixels and bounded caches.
  [Layout allocation comparison](docs/performance/op7.md#renderer-layout-preparation).
- [x] Compare release/LTO/codegen speed, size and reproducibility within image/ESP limits.
  [Release profile comparison](docs/performance/op7.md#release-profile-and-image-budget).
- [x] Add checked SIMD/blits with scalar fallback; AVX requires CPUID/OSXSAVE and
  scheduler extended-state preservation first. The verified compositor path uses SSE2.
- [x] After OP4 and SDK thread/sync ownership, use bounded workers for independent
  jobs/tiles. UI state/inbox/publication retain one owner; use immutable snapshots,
  correct dirty regions/blur halos and blending order.
  [Native SDK raster workers](docs/performance/op7.md#fixed-game-and-native-raster-workers).
- [x] Separate game simulation/rasterization cost from compositor cost.
  [Fixed-scene measurements](docs/performance/op7.md#fixed-game-and-native-raster-workers).
- [x] Traverse wide table column prefixes once without changing scalar geometry.
  Exact four-scene host buffers matched; fixed full and body-only 128-column
  paint took 15.74% and 16.01% less time. Native wide-table validation remains
  unmeasured. [Host evidence](docs/performance/op7-wide-table-host.md)
- [x] Clip straight-alpha RGBA sprite blits before walking pixels. The two
  fixed host blit scenes matched byte-for-byte; the full 16-icon grid and
  nested 5px damage took 32.49% and 96.35% less paired median time. Files UI
  and native guest performance were not measured.
  [Host evidence](docs/performance/op7-rgba-blit-host.md)

Acceptance: scalar/optimized and serial/parallel paths agree on pixels, memory
stays bounded and fixed scenes improve. Keep small jobs serial when coordination
cost exceeds useful work. The compositor's checked SSE2 span blend and the
native two-lane raster benchmark met the fixed-work goals. [Verification](docs/performance/op7.md)

## OP8 — memory, files and I/O

- [x] Batch small heap allocations in bounded per-CPU caches, reclaim cached
  blocks before growth, and index unpinned file pages for allocation-free
  eviction selection. [Heap measurements](docs/performance/op8.md)
- [x] Index MemFS paths, stable node IDs and backend handles. Measure native
  metadata lookup and open/read/close with identical payloads and validate
  descriptor lifetime across rename, unlink and recreation.
  [MemFS lookup measurements](docs/performance/op8.md#memfs-lookup)
- [x] Measure IPC payload copies across the userspace boundary for fixed 4 KiB
  inline and reused shared-page exchanges. Record separate runs with the
  profiler enabled and disabled. [IPC measurements](docs/performance/op8.md#ipc-payload-copies)
- [x] Compare inline IPC, persistent mappings, per-transfer remapping and fresh
  shared objects at 256 B, 1 KiB and 4 KiB. [Mapping measurements](docs/performance/op8.md#shared-buffer-mapping-costs)
- [x] Extend IPC measurements to 16 and 64 KiB and check the parent's shared
  mappings after teardown. [Multipage IPC transfers](docs/performance/op8.md#multipage-ipc-transfers)
- [x] Measure XFR1 shared-buffer round trips and remove redundant userspace
  copies while keeping the receiver's bounded private snapshot.
  [XFR1 shared attachments](docs/performance/op8.md#xfr1-shared-attachments)
- [x] Snapshot guest process RSS and verify lazy anonymous reservations,
  resident `PROT_NONE` pages, shared aliases and reclamation. [RSS measurements](docs/performance/op8.md#guest-process-rss)
- [x] Measure mixed-size heap fragmentation and retain reusable alignment
  prefixes. Compare placement, large-request capacity and allocation cost.
  [Heap fragmentation measurements](docs/performance/op8.md#heap-fragmentation)
- [x] Measure application RSS with live frame buffers and a native worker,
  then verify that window and worker teardown release their mappings.
  [Raster application RSS](docs/performance/op8.md#raster-application-rss)
- [x] Measure host hardware cache events for the fixed allocator contention
  workload. [Host cache counters](docs/performance/op8.md#host-cache-counters)
- [x] Isolate allocator false sharing by comparing dense and cache-line-aligned
  per-CPU magazines. [Allocator cache-line placement](docs/performance/op8.md#allocator-cache-line-placement)
- [x] Measure sequential DunitFS I/O and `fsync` at 4 and 64 KiB over
  emulated AHCI and verify file contents across boots.
  [Sequential DunitFS I/O](docs/performance/op8.md#sequential-dunitfs-io)
- [x] Measure independent MemFS lookups during DunitFS writes. Pin open
  descriptions for descriptor I/O and release the namespace lock before
  acquiring the backend. [VFS contention measurements](docs/performance/op8.md#vfs-contention-during-disk-writes)
- [x] Release the namespace before native path operations wait for the backend.
  Measure independent MemFS lookups while a DunitFS writer and metadata lookup
  contend for the same backend. [Path operation measurements](docs/performance/op8.md#vfs-path-operations-under-disk-contention)
- [x] Identify the VirtIO-blk completion timeout under sustained DunitFS writes.
  Use a timed poll and verify throughput and persistence in TCG.
  [VirtIO completion and persistence](docs/performance/op8.md#virtio-completion-and-persistence)
- [x] Keep two bounded DunitFS read-ahead windows and invalidate overlapping
  ranges before writes and extent reuse. Verify native interleaved reads,
  coherence and VirtIO block traffic.
  [Interleaved DunitFS reads](docs/performance/op8.md#interleaved-dunitfs-reads)
- [x] Keep untouched sectors in read-ahead windows after writes and extent
  release. Verify mixed reads and writes, short I/O, and extent boundary
  handling. The fixed host workload reduced post-warmup read bytes with
  identical block request counts and payloads. The stock VirtIO-blk TCG
  fixture separately passed stream, patch, `fsync` and extent-reuse checks.
  [Sector-granular read-ahead](docs/performance/op8.md#sector-granular-read-ahead)
- [x] Repeat the sequential/interleaved DunitFS, VFS-under-write-load and
  multipage IPC fixtures on the KVM reference runner. Keep AHCI and VirtIO-blk
  results separate and record throughput, overlap tails, `fsync`, copied bytes
  and final backing retirement. [KVM results](docs/performance/op8.md#kvm-storage-and-multipage-ipc-reference)
- [x] Profile shared-buffer publication and IPC with competing pairs. Record
  inbox and shared-registry lock wait/hold, syscall and Rust IRQ-off intervals,
  including bulk DunitFS I/O over AHCI and VirtIO-blk, and guest RSS around
  each transport. [Counter scope and validation](docs/performance/op8-contention.md)
- [x] Reduce cross-inbox lock contention by placing recipient FIFOs in bounded
  shards. Verify prepared capability delivery, retry and resource retirement
  and compare fixed work with and without profiling.
  [Paired IPC series](docs/performance/op8-contention.md#7-december-2026-kvm-results)
- [x] Shrink DunitFS files by retaining their prefix extents and batch zero
  extension within the 64 KiB DMA limit. Verify fragmented allocation,
  failed growth rollback, read-ahead coherence, and persistence on AHCI and
  VirtIO-blk. [Resize measurements](docs/performance/op8.md#dunitfs-file-resize)
- [x] Reduce DunitFS metadata checksum cost with a format-compatible byte
  table. Profile AHCI and VirtIO-blk lock wait and hold alongside bulk I/O,
  and verify partial I/O, permission errors, read-ahead coherence,
  `fsync`, fsck and reboot readback. Record the scope of the host PMU
  counters. [Checksum and controller evidence](docs/performance/op8.md#dunitfs-metadata-checksum)
- [x] Repeat the timed resize and sequential I/O comparisons from the same
  disk snapshot, with alternating image order and separate AHCI and
  VirtIO-blk results. Record the persistent host filesystem and tmpfs control.
  [Repeated comparisons](docs/performance/op8.md#repeated-cold-boot-comparisons-from-one-disk)
- [x] Include the preserved EOF sector in the first contiguous write of a
  zero extension. Three pairs measured growth at 11.177 to 7.866 ms, and
  both final-pair reboot checks passed.
  [Paired resize results](docs/performance/op8.md#contiguous-eof-write-on-file-growth)
- [x] Grow files with a full extent table into their contiguous free tail.
  Verify the fragmented layout, rollback after a short write and zero-fill
  on retry. [Host resize regression](tools/dunitfs_resize_host.rs)
- [x] Reuse one DunitFS slot buffer for generation selection and commits.
  Verify clean generation fallback, degraded reads, bitmap reporting and
  allocation failure on an oversized volume.
  [Host metadata regression](tools/dunitfs_metadata_host.rs) ·
  [QEMU allocation failure suite](tools/test_dunitfs_memory.py)
- [x] Compare dense Btrfs CoW and NOCOW raw images over three alternating AHCI
  pairs with equal write and flush counts. Shrink and grow improved in each
  NOCOW pair, while the 4 KiB write effect changed direction.
  [CoW control](docs/performance/op8.md#ahci-file-cow-control-on-btrfs)
- [x] Retain per-disk QMP I/O and flush counters in the standalone DunitFS
  benchmark alongside guest timing and raw snapshots. Validate counter
  identity, monotonicity and the fixed six trials per transfer size in host
  tests. These diagnostics do not establish an AHCI timing improvement.
  [Command-window accounting](docs/performance/op8.md#ata-command-timing-for-4-kib-writes)
- [x] Qualify opt-in per-command QMP backend accounting on the disposable
  AHCI TCG resize and reboot-read diagnostic. Verify separate compiler,
  benchmark and persistence counters against the aggregate, without
  interpreting the extra sampling as a timing result.
  [AHCI TCG command-window witness](docs/performance/op8.md#ahci-tcg-command-window-qualification)
- [x] Batch DunitFS allocation bitmap updates without changing first-fit,
  the on-disk bytes, or publication order. Verify fragmented shrink, freed
  sector reuse, and CRC-valid remount in the host filesystem fixture.
  [Bitmap update scope](docs/performance/op8.md#dunitfs-allocation-bitmap-updates)
- [ ] Resolve the 4 KiB AHCI write slowdown and remaining shrink latency on the
  Btrfs-backed reference. Keep the controller wait and fsync measurements
  alongside the checksum comparison. The ATA trace attributes 96.44% of
  command time to flush in the measured 4 KiB trials. The repeated resize
  comparison led to withdrawal of the batching candidate. A write-cache
  control still gave most command time to explicit flushes.
  [Cache-mode results](docs/performance/op8.md#ahci-write-cache-control-on-btrfs)

OP8 closes with repeatable gains on the selected fixed workloads, bounded
memory and contention under load, and passing fsck/recovery, stop/start
persistence, low-memory and resource-retirement checks. Keep remaining
tradeoffs visible, including any higher idle VFS tail latency.

## OP9 — final matrix and regression protection

Compare a pinned baseline and candidate on the OP0 reference platform. Use
1/2/4/8 vCPUs in separate KVM and TCG series. Record CPU placement and which
rows use cold boots, warm repetitions or both. Use the same display backend,
resolution, effects and input for each before/after pair. The baseline and
candidate must share guest work and correctness assertions.

| Scene | Existing entry point | Evidence to retain |
| --- | --- | --- |
| Dispatch and CPU scaling | [OP9 CPU series](docs/performance/op9-cpu.md), [OP4 dispatch suite](docs/performance/smp.md#op4-verification) | Checked fixed work with enough runnable workers for each tested topology, worker overlap, `S(N)`, migration, and separate independent-job throughput. The two-worker OP4 fixture remains a correctness check. |
| Boot, idle and deadlines | [OP9 boot and idle](docs/performance/op9-cpu.md#boot-and-idle), [OP5 idle checks](docs/performance/scheduler-profile.md#idle-and-deadline-checks) and [OP2 deadline matrix](docs/performance/op2.md) | Cold boot readiness, idle CPU time and timer count, ordered deadline/remote-wake delivery and wake tails under load. |
| Idle and loaded desktop | [DWM cadence reference](docs/performance/measurements.md#dwm-cadence-on-kvm), [OP5 loaded GUI](docs/performance/scheduler-profile.md#loaded-gui-acceptance) and [OP6 input pipeline](docs/performance/op6.md) | 1080p and a heavier supported mode, single and multiple active clients, per-event publication/frame tails, missed deadlines, queue loss and exact app state. |
| Raster and display | [OP7 fixed raster scene](docs/performance/op7.md#fixed-game-and-native-raster-workers) and `tools/gpu_scanout_markers.json` | Pixel parity, worker and frame retirement, simulation/raster/publication split, and separate software and VirtIO-GPU 2D results. Retain the software path when evaluating the faster backend. |
| Memory, filesystem and IPC | [OP8 benchmark recipes](docs/performance/op8.md) | RSS/pressure, `fsync` plus reboot readback, cross-client checksum and no leaked mappings or descriptors. Record lock and IRQ-off hotspots from the loaded runs. |

- [x] Run storage and read-ahead correctness checks in the build workflow.
  Keep native DunitFS timings and optional block traces in the standalone
  benchmark. [Storage regression checks](docs/performance/op8.md#interleaved-dunitfs-reads)
- [x] Establish a terminal CPU reference with checked equal work, independent
  job throughput and sampled overlap and migration on 1/2/4/8 vCPUs. Record
  KVM and TCG separately with observed CPU placement and boot provenance.
  [CPU reference measurements](docs/performance/op9-cpu.md)
- [x] Record cold terminal readiness, per-vCPU idle runtime and guest timer
  deliveries on the CPU reference. Exercise production clock fallback and
  `smp=off` with four hardware vCPUs, and verify deadline and AP wake behavior.
  [Boot and idle verification](docs/performance/op9-cpu.md)
- [x] Retain raw results, image hashes, commands, QEMU/host metadata,
  marker outcomes and measured spread for the verified reference rows.
  Include production fallback and `smp=off` in the reference runner.
  [Integrated reference](docs/performance/measurements.md#integrated-op0-and-op9-reference)
- [x] Keep functional contracts, including the
  [kernel entry flags regression](docs/architecture/kernel-entry-flags.md), in
  smoke CI. Run the long matrix separately and enforce the calibrated KVM CPU,
  loaded input and 1080p drag checks on the pinned runner.
- [x] Record the before/after comparison and link to raw measurements.
  Include the failed idle and drag checks, the UP raster tradeoff and the
  current I/O limits. [Desktop comparison](docs/performance/measurements.md#window-drag-and-exact-rounded-corners),
  [CPU and idle comparison](docs/performance/op9-cpu.md#9-december-2026-kvm-results).
- [x] Calibrate and verify a separate 1440p work and publication-gap budget
  over five candidate boots with matching pixels.
  [Desktop comparison](docs/performance/measurements.md#window-drag-and-exact-rounded-corners)
- [x] Verify per-event loaded latency, the fixed 240-frame peer workload
  and concurrent publication in ten two-client boots.
  [Two-client results](docs/performance/measurements.md#two-publishing-clients)
- [x] Reach the 33 ms p95 and 50 ms p99 reference gates with two clients
  publishing. Five pairs measured p95 of 26.40–27.49 ms and p99 of
  31.21–39.37 ms across profiling modes.
  [Paired results](docs/performance/measurements.md#reused-sdk-buffer-imports)
- [x] Meet the 16.67 ms work ceiling over the profiled two-client reference.
  The five profiled boots gave a maximum of 8.744 ms, with both input
  percentiles also within their ceilings.
  [Final reference](docs/performance/measurements.md#first-frame-work-and-exact-compositing)
  Track the storage performance gate in OP8.
  The [bare-metal roadmap](DUNIT_OS_BARE_METAL_ROADMAP.md)
  covers physical scanout and controller recovery. The
  [platform roadmap](DUNIT_OS_PLATFORM_ROADMAP.md) covers display backend development.

The [vertical box-filter comparison](docs/performance/op7.md#vertical-box-filter)
adds exact-pixel checks and paired host evidence for the software raster row.
It does not replace the guest display comparison or close any OP9 budget.

The [rounded vertical-gradient comparison](docs/performance/rounded-gradient.md)
retains byte-identical host pixels and improves the fixed vertical paints.
The SDK effects smoke passed in QEMU TCG. These results cover the software
raster path, not desktop frame-time or an OP9 timing budget.

The [SDK canvas-overlay comparison](docs/performance/canvas-overlay.md)
retains exact pixels and reduces the fixed mixed-alpha host paint work.
The separate QEMU TCG canvas smoke verified stale snapshot deferral and
complete maximize/restore publications. It does not close an OP9 budget.

The [rounded group mask](docs/performance/rounded-group-mask.md) preserves
exact pixels and reduces host work for large masks. Separate QEMU TCG boots
verified the backdrop goldens and the [pinned raster workload and worker
completion](docs/performance/op9-raster-fixed-work.md). The guest checks do
not establish timings or close an OP9 budget.

The [CPU summary](docs/performance/op9-cpu.md) retains between-boot medians,
ranges, median absolute deviations and sample counts alongside the original
pooled acceptance gates. Host replay of the archived measurements preserves
the original summaries; no new CPU scaling measurement is implied.

The [private G2 TCG run](docs/performance/g2-qemu-host-trace.md#22-december-2026-native-capture)
adds an exact-pixel and process-retirement witness, with guest legacy copy/request
accounting separated from QEMU command dispatch. The low-level same-active
backing result is separate from the desktop replacement scroll. Neither changes
any calibrated OP9 numeric budget.

OP9 closes when the mandatory matrix passes its correctness and agreed numeric
gates and demonstrates scaling of useful work. A missed gate leaves its row
open with the failing run and measured bottleneck recorded. Physical hardware
and scanout claims require the evidence defined by the bare-metal roadmap.

## Order and verification

The completed SMP implementation followed CPU-local entry, isolated AP bring-up,
pre-dispatch ownership checks, concurrent dispatch and scheduling profiles.
OP9 retains the calibrated OP0 baseline and uses the remaining OP8 comparison
and loaded desktop measurements to close the open rows.

Keep commits independently meaningful and verified. Serialize shared builds/VMs;
start with host checks and exact-Makefile kernel compilation, then a narrow native
scenario through `tools/qemu_test.py`, broadening only for unresolved concerns.
Reuse compatible images. Set CPU count explicitly with `--cpus`; do not combine
it with raw `-smp`. Record commit, command, raw results, assertions and limitations
for each completed item. ABI, public stats, GUI wire, scheduling policy and other
system-contract changes follow the [contributor approval boundaries](.github/CONTRIBUTING.md#safety-and-compatibility).
