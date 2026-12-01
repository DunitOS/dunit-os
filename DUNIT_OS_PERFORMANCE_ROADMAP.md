# Dunit OS performance and SMP roadmap

Updated 1 December 2026. OP0–OP3 are partial. Finish the OP3 safety gates
before OP4 application dispatch. This track complements the
[technical roadmap](DUNIT_OS_TECHNICAL_ROADMAP.md); it does not close M7.
Implementation details and evidence are in [SMP](docs/performance/smp.md),
[measurements](docs/performance/measurements.md) and
[GUI performance](docs/performance/gui-performance.md).

## Goal and current limits

Reduce useful-work time, input latency and frame-time variation; improve
throughput with more CPUs at identical workload and image quality. First targets
are 1/2/4/8 vCPUs, desktop/text/scrolling/IPC/files and Rust/C CPU workers. Add a
fixed software-rendered game benchmark; include Minecraft only after a
reproducible build and scene exist. CPU/SMP is the first path; measure the
software renderer's limits before proposing GPU acceleration. NUMA, CPU hotplug
and hard real-time guarantees are outside this first pass.

The verified TCG matrix boots up to eight CPUs, but applications remain
`scheduler=up dispatch_cpus=1 APs=parked`. APs run isolated hardware/PMM probes.
CPU count, AP boot and `online=4` do not prove simultaneous useful execution.
KVM runs verify native correctness on this runner. The calibrated KVM
performance baseline is still open. q35 uses validated HPET with a 10 ns
counter step and PIT fallback; timer events are still PIT 100 Hz. Counter
resolution is not wakeup latency. Historical PIT elapsed and host/QMP stream
measurements do not establish per-event tails or input-to-photon latency.

| Stage | Status | Remaining acceptance |
| --- | --- | --- |
| OP0 | Partial | KVM runner, remaining scenes, full telemetry, budgets/noise |
| OP1 | Partial | Remote lifecycle/cancellation and IRQ/preemption/idle model |
| OP2 | Partial | Timer event model, x2APIC/KVM/hardware platform coverage |
| OP3 | In progress | IRQ-off bounds and lock ordering |
| OP4 | Prepared only | AP application dispatch, remote wakeups, migration and overlapping execution |
| OP5 | Not started | Scheduler scaling, accounting and latency |
| OP6–OP8 | Open | New profile-driven input, rendering, memory and I/O work |
| OP9 | Open | Final correctness/scaling/performance and regression matrix |

A completed subtask below is a narrow implementation with evidence. It does
not imply acceptance of its whole stage. `[x]` marks that completed subtask;
`[ ]` marks work or acceptance that remains open.

## 17 November checkpoint

`e74aebc` adds the post-cleanup exit-publication fence; OP3 remains in progress.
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
Next OP3 work remains remote stop/cancel, bounded IRQ-off driver/heap work and
the full lock-order/VM/DMA final-reader gates listed below.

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
noise; increase repeats and report intervals when needed. Aggregate opt-in
profiling, measure its overhead and avoid per-event serial output in hot paths.

For fixed work use `S(N)=T(1)/T(N)` and `E(N)=S(N)/N`; report throughput of N
independent jobs separately. TCG establishes correctness/fallback; scaling
claims require KVM or hardware with enough host cores.

Proposed OP0 budgets, still unachieved: on a fixed KVM platform at 1920×1080,
60 Hz / 16.67 ms per complete desktop frame, p95 input→publication ≤33 ms and
p99 ≤50 ms during defined normal UI plus CPU load. Freeze scene, refresh rate
and allowed missed-deadline fraction in OP0. Publication is not physical scanout.
Games, blur and larger resolutions need separate budgets. Initial independent
CPU-work targets are ≥1.5× on two CPUs and ≥2.5× on four; measure eight separately.
These targets do not apply to inherently serial apps.

## OP0 — reproducible baseline and instrumentation

- [x] Record GUI wheel/short-field/long-field/selection-drag/wheel-burst benchmarks.
- [x] Run equal-work CPU/pthread workers on 1/2/4/8 CPUs with checked data/checksums.
- [x] Measure allocator and MemFS I/O workloads.
- [x] Retain metadata/JSON provenance and distinguish PIT, host-wall and unmeasured metrics.
- [x] Record checked queue/dispatch before/after series.
- [x] Run native two-process IPC ping-pong with warmup and five 1,000-round-trip trials.
- [ ] Add idle/startup, loaded/multi-client and fixed-game scenes.
- [ ] Establish the KVM reference machine, noise estimates and numeric budgets.
- [ ] Measure profiler overhead, CPU accounting, per-event latency tails,
  queue/wait telemetry and RSS. Existing correctness tests are not these baselines.

Acceptance: one harness command reproduces equal data/pixels/counters, raw
repeats and noise. A TCG baseline is usable while KVM remains unavailable;
the KVM performance gate stays open.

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
- [ ] Complete remote execution/cancellation and IRQ/preemption nesting/idle semantics.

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
- [ ] Define precise timer events/wakeups and add x2APIC/KVM/real-hardware coverage.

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

- [x] [Fence exit publication through cleanup](docs/performance/op3-lifecycle.md):
  revoke unused execution admission, exclude wait/reap/replace during finalization,
  release fd/TLS/VM/HAL backing before publishing status, and keep private TLS
  cleanup idempotent without weakening public munmap. This does not stop a remote
  active executor or close the remote cancellation gate.

- [x] Enable interrupts only after syscall scratch/FPU state and kernel stack are
  established, then close an IRQ-disabled return boundary after handler guards
  unwind. Ordinary reschedule IPI generations distinguish receipt from actual
  HAL handback; CPL0 IRQs and all NMIs return to their interrupted context.
  Native probes preserve syscall results, GPR/SIMD/TLS and lock exclusion.
  This does not authorize remote stop/cancel or reclamation.

- [x] Bound framebuffer source validation to one-page scopes and source copies
  to 4 KiB per mapping pin, release the VM guard before scanout writes, and
  retain display owner/geometry through a separate access scope. Other syscall,
  driver and heap IRQ-off work remains open; see [present ownership](docs/performance/framebuffer-progress.md).

- [x] Copy bulk input and fixed-length strings through page-aligned mapping
  scopes of at most 4 KiB; allocate owned output before mapping guards and parse
  UTF-8 afterward. Host checks reject allocator activity under the mapped guard
  and cover inter-chunk unmap/permission loss. Copyout, outer IRQ guards and heap
  latency remain separate open work. See [source-copy scope](docs/performance/user-copy-progress.md).

- [x] Prepare poll and wait-set requests outside the outer IRQ guard and
  narrow attached IPC send to the capability/publication transaction. Preserve
  wait generation checks and preflighted reply writes. See
  [wait and IPC scope verification](docs/performance/wait-ipc-scopes.md).

- [x] Remove the syscall-wide IRQ guard from file capability open/operations.
  Release the VFS namespace before opening on the pinned backend and check
  child grants with the parent pin in one task scope. Backend and mapping
  critical sections still need their own bounds.
  [Native and host checks](docs/verification/op3-filecap-elf-2026-11-21.json)

- [x] Allocate and retire PTY ring storage outside the IRQ-safe table guard.
  Copy wrapped reads in two spans and limit PTY read scratch to the ring
  capacity. [Host and native checks](docs/verification/op3-pty-elf-2026-11-22.json)
- [x] Reuse the prepared ring operations for anonymous pipes. Allocate backing
  outside the registry guard, recheck readers and capacity before publishing,
  and retire the final buffer after unlocking. Preserve pipe restart and EOF.
  [Pipe and interpreter checks](docs/verification/op3-pipe-handoff-2026-11-22.json)
- [x] Move contiguous PMM allocation and rollback out of the heap free-list
  guard. Serialize growth attempts separately and reuse a newly freed block
  before publishing new backing. PMM search and growth coordination still
  need IRQ-off latency measurements.
  [Heap and DSO verification](docs/verification/op3-heap-dso-2026-11-22.json)
- [x] Remove coarse `InterruptGuard` spans across display `set_mode`, thread/TLS
  teardown (`release_finished_thread`, `wait_thread`), `remove_waiter` pending
  drop, and wake/futex/signal notification loops so hardware polling, TLB
  invalidations, wake callbacks and drops run with IRQs enabled.
- [x] Unify group cancellation (`cancel_group_and_notify`), fix `>32`-member
  wait-queue overflow without spurious unrelated wakes (`parking::cancel_waiters`),
  enable pre-HAL cancelled thread finalization (`begin_dispatched` /
  `retire_cancelled`), close the `create_user_thread` TLS leak on dead owner,
  and prevent cancelled `Lease::drop` re-enqueue (`execution_smoke.rs`).
- [x] Retain VirtIO-GPU shared-frame pins through device ownership and unpin
  outside the display guards after fenced retirement or confirmed device reset.
  Reject malformed completions and keep backing pinned if reset is unconfirmed.
  Host and QEMU checks cover this path; physical-device DMA recovery is still open.
- [x] Acquire and release display leases outside the task lock. Roll back the
  lease if handle publication fails and avoid reversing the display-access to
  user-mapping lock order during concurrent presentation and handle changes.
- [x] Pin immutable shared frame lists in constant time for mappings and DMA.
  Detach the final object under the registry lock and release frames afterward.
  The boot probe checks that snapshot readers outlive the shared ID and delay
  PMM reclamation until the final snapshot is dropped.
- [x] Allocate and zero shared backing before taking the task lock. Publish
  its ID and caller ownership together after revalidation. The smoke kernel
  checks interrupt state and the native VM suite checks size limits and 8 MiB
  allocation and reclamation.
- [x] Detach the last shared backing during close, unmap, and mapping rollback.
  Reclaim it after the task guard restores the caller's interrupt state.
  Host probes cover cleanup after errors, reentry, and nested IRQ guards.
- [x] Build the lazy-file protection plan from intersecting VMAs. Sparse
  anonymous ranges need no per-page planning under the task lock.
  The scale test protects and unmaps a sparse 1 TiB reservation.
- [x] Walk range edits one leaf table at a time, pruning empty tables once
  per batch and reclaiming after acknowledged TLB invalidation. The AP
  probe checks that adjacent translations refresh with one NMI acknowledgement
  per active remote CPU for each leaf edit. Range-wide IRQ scopes remain open.
- [x] Defer bulk `munmap` PMM releases until after task and address-space
  unlock. The detached frames carry their own reclamation lists after TLB
  acknowledgement, so retirement needs no heap allocation. The AP probe
  checks delayed table reclaim and the VM suite checks a dense 4 MiB unmap.
  Replacement mappings retain immediate reclaim so the same call can use it.
- [x] Prepare copy-on-write frames before replacing borrowed PTEs during
  `mprotect`. Copy directly into the final frame and retain the old PTE on
  allocation failure. The file-mapping suite exercises real PMM exhaustion
  and retries the protection change after returning memory.
- [x] Pin each CoW source across an IRQ-enabled allocation and copy. Recheck
  the cache reference and PTE under the task and address-space locks before
  installing the private frame. Retire file VMA metadata only after the range
  protection succeeds. Native checks cover pressure and hole rejection.
- [x] Validate eager coverage by leaf-table runs between lazy VMAs, with the
  first hole ending validation. A mixed native range covers eager boundaries,
  untouched lazy pages, and strict hole rejection for unmap and protect.
- [x] Install eager `PROT_NONE` and guard pages as non-present on the first
  PTE write. The mapping transaction skips the second protection walk and
  shootdowns. The native VM suite checks initial faults on both guards and
  eager `PROT_NONE`.
- [x] Skip PTE writes and TLB shootdowns for unchanged range permissions.
  The AP probe checks that repeating protection preserves accessed bits and
  sends no remote invalidation, while an actual permission edit still does.
- [x] Update anonymous lazy VMA permissions in place, reserving capacity only
  for newly split boundaries. The address-space probe checks that unchanged
  permissions leave one interval and a changed middle keeps both neighbors.
- [x] Transfer a fault's page-cache reference only when it installs the PTE.
  A competing fault drops its own reference after releasing the task lock.
  The address-space probe checks duplicate installation and final unmap.
- [x] Hold the file descriptor across lazy fault I/O and revalidate the mapping
  and file offset before publishing a PTE. The resource probe checks descriptor
  lifetime, a valid split, and rejection of a replacement at the same address.
- [x] Reuse resident file pages when repeating `PROT_NONE` or restoring access.
  The file-mapping suite checks shared read access and private CoW after
  protection is restored, including ranges with initially untouched pages.
- [x] Release the page-cache lock after detaching each OOM reclaim victim.
  The shrinker returns frames to PMM between scans, with no heap scratch.
- [x] Make heap-growth reclaim skip a busy page cache. The boot probe holds
  the cache lock and verifies that a PMM backing shortage returns promptly.
- [x] Scan fully occupied or free PMM bitmap bytes as units during contiguous
  allocation. Host coverage checks first-fit across mixed bytes and a
  DMA ceiling inside the final byte.
- [x] Return unpublished heap backing in one PMM transaction using bitmap
  byte masks. Host and AP probes mix single-frame and contiguous release.
- [x] Reserve free PMM runs by masking the edge bytes and filling the interior
  bytes under one lock. Host checks cover mixed boundaries, DMA ceilings and
  80,000 concurrent allocations and handbacks. Native PMM and heap workloads
  passed on 1/4/8-vCPU KVM.
- [x] Read heap statistics in constant time under the allocator lock. Host
  tests check split, merge, rollback and concurrent allocation; the 4-vCPU
  KVM scale/OOM suite verifies recovery and normal system statistics.
- [x] Stop a single CPL3 task on an AP with the ordinary reschedule IPI. The
  isolated boot probe covers remote kill, post-return parent wait, restored CR3,
  and reclaim of a shared page after the final reader. Group cancellation and
  the concurrent workload matrix remain open.
- [x] Retry an outstanding reschedule ticket on a later stop notification. The
  AP probe reserves an undelivered request and verifies acknowledgement only
  after the stop returns through HAL.
- [x] Revoke execute access on a live AP address space. The isolated CPL3
  probe warms the RX translation and gets a page fault after the BSP changes
  it to NX while the AP waits on a shared page.
- [x] Retire the VirtIO-blk ring, metadata and data frames once the device
  confirms reset. An unconfirmed reset keeps them quarantined. Host fault
  tests cover both outcomes using the production transfer path.
- [x] Keep a cancelled Ready task dispatchable for cleanup when cancellation
  races a completed HAL handback. The execution probe checks requeue after
  return and verifies that the next admission cannot enter HAL.
- [x] Retire the old dispatch address-space pin after dropping the mapping
  guard and restoring the caller's interrupt state. CR3 and the CPU-local
  mapping pointer are published before the old root can be freed.
- [x] Fence group exit when the main thread returns while a sibling still
  executes on another CPU. The last handback permits one cleanup owner, with
  status hidden through sibling cleanup and root release. Native probes run
  joinable and detached AP siblings alongside the BSP owner. Yield and park
  restore the caller's root before releasing the execution lease.
- [x] Repeatedly migrate an isolated CPL3 task from AP to BSP after an
  acknowledged reschedule. The native matrix checks shared-page handoff,
  GPR/SIMD state, waitable exit and frame reclamation over 16 rounds.
- [x] Detach group members one at a time without growing a retirement vector
  under the registry lock. Remove detached members' wait registrations
  directly and exercise the stale-registration case in the execution probe.
- [x] Use bulk RAM copies in the validated user-copy scopes. Input remains
  page-bounded and output completes full-range preflight before the first
  write. Host coverage checks zero writes when the tail page is inaccessible.
- [x] Run concurrent group exit on a shared root with up to three live AP
  siblings. Confirm every return and shared-frame retirement before consuming
  the owner status. The probe mixes joinable and detached siblings.
- [x] Reject nested user entry while the outer HAL escape frame owns the
  CPU-local syscall context. The native syscall/IPI probe tries nested
  entry and verifies that the outer call resumes with its state intact.
- [x] Measure outer Rust IRQ guards through a full 1920×1080 present and
  VirtIO-GPU publication. The 4-vCPU KVM smoke recorded 18,480 ns maximum
  and 11 PIT deliveries. See [framebuffer progress](docs/performance/framebuffer-progress.md).
- [x] Keep software entropy generation and synchronous VirtIO-RNG request
  polling outside their own IRQ-masking guards. The timer uses try-lock
  and skips jitter sampling while the CSPRNG is busy. The 4-vCPU KVM native
  descriptor suite passed with VirtIO-RNG seeding and `getrandom` checks.
- [x] Probe readiness through the same descriptor snapshot that matched the
  armed identity. A concurrent close/reuse can no longer redirect either
  WaitSet probe to the replacement descriptor. Host tests count one lookup
  per resumed interest. Native WaitSet and musl epoll passed on 4-vCPU KVM.
- [x] Commit capability receive under the address-space pin and the verified
  IPC head, so a second consumer or a revoked output cannot cause stale or
  partial publication. Host tests cover both failures and the native file
  capability suite passed on 4-vCPU KVM.
- [x] Commit received FDs under task → address space → IPC. The 4-vCPU KVM
  regression forces descriptor exhaustion after the first install and checks
  rollback, untouched output and successful retry of the same packet.
- [x] Restore IF between attempts when an IRQ-enabled caller waits for a
  contended IRQ-safe lock. The native syscall probe waits for an AP lock owner
  that releases only after three BSP PIT deliveries, then checks IF is
  masked under the acquired guard and restored on release.
- [x] Drain unread IPC attachments before normal group exit becomes visible.
  The native FD suite leaves the last VFS reference to an unlinked file in
  an unread packet and checks that no open descriptions survive exit.
- [x] Keep detached capabilities owned through transfer. A refused direct
  transfer restores the original slot, and an unaccepted IPC duplicate
  retires after task unlock. Native checks cover a dead target and last
  shared-frame reclamation; host checks force rejection after duplication.
- [x] Use the original descriptor snapshot for VFS read, write, stat, seek
  and truncate. Closed VFS descriptions cannot be reused on identifier wrap.
  The native VFS matrix covers descriptor and backend behavior on 4-vCPU KVM.
- [x] Publish idle intent before the last ready-queue check and wake a remote
  idle CPU after enqueue unlock. The 4-vCPU KVM IRQ probe commits AP idle
  with its timer masked, then verifies the AP observes the BSP's new ready
  entry without creating an execution-stop ticket.
- [x] Release owner task and shared signal state before selecting an unmasked
  sibling. This removes the inverse of thread → shared signal state.
  The native signal suite masks the owner, delivers to the sibling and checks
  the handler runs on that thread.
- [x] Let task and registry guards manage their own IRQ state during lookup
  and revalidation. A contended task acquisition can now keep IRQs enabled
  up to the successful lock attempt. Host access and retirement tests and
  the 2/4/8-vCPU KVM execution matrix cover the changed scopes.
- [x] Run syscall return policy with IRQs enabled. The final assembly boundary
  checks the CPU-local reschedule generation without locks and retries when a
  CPL0 IPI delivered a new request. Native IRQ progress and the host mailbox
  tests cover result preservation and handback acknowledgement.
- [x] Defer deadline and network readiness wakeups from kernel-mode hardware
  IRQs to interruptible boundaries. Native terminal and E1000 network-service
  checks cover timer wakeups, packet readiness and service restart on 4-vCPU KVM.
- [x] Keep VFS namespace, backend I/O and file-backed fault fill interruptible.
  Spawn releases the namespace before committing the child cwd. 4-vCPU
  KVM checks cover an actual dirty DunitFS commit with IF set, lazy file
  faults, cache invalidation, and CoW/OOM retry.
- [x] Keep heap free-list search and growth, PMM allocation and page-cache
  bookkeeping interruptible. The native IRQ probe receives PIT ticks while
  holding both heap guards. Host PMM contention and native sparse VM/OOM
  recovery checks cover allocation, rollback and reclamation.

Remaining gates, in order:

- [ ] Bound end-to-end IRQ-off syscall/frame-present work and complete remaining
  driver/heap edges. The present probe measures Rust guards. Assembly syscall
  entry/return timing and the remaining caller and device IRQ scopes still need
  bounds.
- [x] Verify stop acknowledgement and deferred group finalization. The native
  execution matrix stops live AP siblings and cancels a sibling parked in
  `Sleep`, covering joinable and detached records. Waitable exit follows the
  final HAL handback and cleanup. The syscall probe rejects nested entry
  while an outer HAL frame is active and verifies the outer user's state.
- [ ] Complete lock ranking/reentry for registry/task, VFS/task snapshots, waits, IPC/handles,
  heap/PMM/VMM and devices. Never sleep under a spinlock or wait for an ack while
  holding a lock the receiver needs. Extend the verified syscall/IPI boundary to
  the remaining IRQ-off sections.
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
  Physical-controller validation is tracked in OP9.

Acceptance: no stale mappings, double frees, deadlocks or capability leaks.
General AP userspace dispatch is prohibited until these gates pass.

## OP4 — concurrent process/thread scheduling

- [x] Prepare exclusive CPU/generation/task execution reservations: enter Running
  before HAL and forbid readmission until return/cleanup handoff finishes.
- [x] Check retirement across owner/thread groups; pass actual-lease host stress
  and native UP regressions.
- [ ] Enable AP application dispatch only after every OP3 safety gate passes,
  retaining the exclusive Ready→Running(cpu) claim.
- [ ] Add remote cancellation and stop acknowledgements for concurrent executors.
- [ ] Implement remote wakeup/reschedule IPIs and race-safe block/wake/deadlines.
- [ ] Provide CPU-local idle and preserve GPR/FPU/TLS across preemption/migration.
- [ ] Demonstrate checked useful application overlap on different CPUs.

One ready queue is acceptable for the first correct scheduler; a kernel-wide
lock serializing all syscalls/runtime is not the performance goal.

Acceptance: workers/pthreads overlap on different CPUs and produce checked useful
results. On 1/2/4/8 CPUs stress shared memory, mutex/condvar/futex, IPC,
join/detach, kill/exit and FPU/TLS. Show KVM scaling against one CPU separately.

## OP5 — scheduler scaling and predictable latency

- [ ] Profile contention/migration/cache locality before choosing per-CPU ready
  queues, remote enqueue and bounded balancing.
- [ ] Add CPU accounting and wakeup→run latency measurement.
- [ ] Shorten non-preemptible/IRQ-off sections.
- [ ] Provide interactive policy without starving background jobs.
- [ ] Add idle/deadline/tickless work after timer correctness.

Acceptance: loaded GUI meets OP0 budgets, no starvation/lost wakeups or busy idle,
and scaling improves or evidence shows the shared queue is not yet the limit.
Extra timer interrupts alone are not an optimization.

## OP6 — input, IPC and SDK latency

- [x] Wake an idle desktop frame for a visible window's accepted commit once the last
  presenting frame's interval has elapsed. Retain FrameDone after composition
  and record [the TCG comparison](docs/performance/idle-commit-wake-2026-11-21.json).
- [ ] Measure queue→scheduling→IPC→client update/render→commit/composition,
  queue depth and burst recovery.
- [ ] Remove unnecessary wakes/copies/syscalls and batch bounded updates while
  preserving key/button ordering, wheel detents, LOST_BEFORE recovery, cursor
  modes and transfers.
- [ ] If FrameDone is a limit, define bounded frames in flight, backpressure and
  resize cancellation; published buffers remain immutable until final release.

Acceptance: p95/p99 and backlog improve on UP and SMP while exact text, selection,
undo, transfers, cursor lock, resize and frame completion remain correct.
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
- [ ] Profile damage/occlusion, layout/diff, glyph/text caches, SVG/icons,
  ARGB/blur and memory bandwidth.
- [ ] Remove repeated layout/allocations/repaints with proven pixels and bounded caches.
- [ ] Compare release/LTO/codegen speed, size and reproducibility within image/ESP limits.
- [ ] Add checked SIMD/blits with scalar fallback; AVX requires CPUID/OSXSAVE and
  scheduler extended-state preservation first.
- [ ] After OP4 and SDK thread/sync ownership, use bounded workers for independent
  jobs/tiles. UI state/inbox/publication retain one owner; use immutable snapshots,
  correct dirty regions/blur halos and blending order.
- [ ] Separate game simulation/rasterization cost from compositor cost.

Acceptance: scalar/optimized and serial/parallel paths agree on pixels, memory
stays bounded and fixed scenes improve. Keep small jobs serial when coordination
cost exceeds useful work.

## OP8 — memory, files and I/O

- [ ] Measure allocator contention/fragmentation, cache misses/false sharing,
  shared-buffer/IPC copies and RSS.
- [ ] Apply bounded batching/locality/per-CPU caches and reclamation to observed limits.
- [ ] Optimize VFS lookup/buffering/block I/O without changing coherence, rights,
  partial I/O, errors, durability or disk format merely for a benchmark.
- [ ] Avoid global locks or IRQ-off sections spanning large copy/syscall/driver work.

Acceptance: fixed-work throughput/latency/memory improve; fsck/recovery,
persistence/reboot and memory-pressure regressions remain green.

## OP9 — final matrix and regression protection

- [ ] Compare 1/2/4/8 CPUs, KVM/TCG separately, cold/warm and idle/loaded at fixed
  scenes/effects and normal/heavier supported resolution.
- [ ] Keep short correctness/smoke CI separate from long stress/performance runs.
- [ ] Enable numeric thresholds only after stable-runner OP0 noise evidence.
- [ ] Publish before/after latency/frame distributions/scaling/throughput,
  lock/IRQ-off hotspots, RSS and limitations.
- [ ] Validate controller recovery and final DMA retirement on physical
  AHCI/SATA and hardware-backed VirtIO. The OP3 software tests cover
  emulated controllers and modeled completion/reset faults.
- [ ] If software rendering remains the limit, propose GPU/virtio-gpu separately
  with a software fallback.

Acceptance: SMP performs concurrent useful work and provides measured benefit,
UP regressions have explained tradeoffs, and agreed budgets pass. Unmet budgets
leave the stage open with the observed bottleneck. AP boot, average FPS or one
successful run do not close this roadmap.

## Order and verification

Critical path: `OP0 → OP1 → OP2 → OP3 → OP4 → OP5 → OP9`. Isolated AP boot/park
may follow CPU-local entry/audit without entering shared process/VFS/heap paths.
Complete ownership and remote-memory safety are required before OP4. Serial
OP6/OP7/OP8 optimizations may follow OP0 profiles; parallel SDK workers additionally
need OP4 and thread/sync. OP9 includes the mandatory scenes from OP6–OP8.

Keep commits independently meaningful and verified. Serialize shared builds/VMs;
start with host checks and exact-Makefile kernel compilation, then a narrow native
scenario through `tools/qemu_test.py`, broadening only for unresolved concerns.
Reuse compatible images. Set CPU count explicitly with `--cpus`; do not combine
it with raw `-smp`. Record commit, command, raw results, assertions and limitations
for each completed item. ABI, public stats, GUI wire, scheduling policy and other
system-contract changes follow the [contributor approval boundaries](.github/contributors/CLAUDE.md).
