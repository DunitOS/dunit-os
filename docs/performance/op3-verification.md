# OP3 verification

## Lock order and interrupt reentry

| Scope | Acquisition and release |
| --- | --- |
| Tasks and dispatch | Copy the task Arc under the registry and release the registry before locking the task. Revalidate under task → registry. A mutation may take the address space before the registry. The run queue releases its guard before validating candidates. The CPU-local dispatch scope publishes the new root and retains its Arc before HAL, then restores the caller's root, PID and stack before releasing ownership. |
| Waits and signals | A park registers under task → registry → wait queue, with the address space pinned first for a futex compare. Wake detaches a selected generation under the queue guard and reacquires the task afterward. Signal delivery takes task → registry → shared signals to claim a pending signal before copying its frame. The sender releases the owner task and shared signals before selecting a sibling. Idle checks queue state with IF enabled and uses atomics plus `STI; HLT` for the final handoff. |
| VFS, IPC and handles | Copy owning descriptors before namespace or backend work. VFS namespace → backend serializes file operations. Spawn releases the namespace before committing cwd. IPC receive takes task → mapping → IPC to commit the observed packet and descriptors. Send takes target task → IPC → registry for recipient validation. IPC, PTY, pipe and wait-set notifications and final resource drops run after their owner guards. |
| Heap, PMM and VMM | Heap growth obtains and returns PMM backing outside the free-list guard. PMM drops its bitmap guard before requesting cache reclaim. The shrinker detaches cache entries before frame return, and growth skips a busy cache. Address-space → MMIO state → TLB sender orders mapping changes and canonical kernel tables. Acknowledgements come from the lock-free NMI receiver on an IST stack. The sender keeps interrupts enabled in runtime paths and retains detached pages through the exact acknowledgement. |
| Devices | Display access serializes presentation and lease changes. It pins each source chunk separately and releases metadata before entering a mapping scope. Block registry lookups release before I/O. E1000 session → IRQ source covers source publication and retirement, MMIO masking and rearm. IRQ reads each source's cause once, masks that NIC and publishes deferred work. Ring draining, RX/TX copies and poll wakeups run with IF enabled. xHCI polls at deferred tick boundaries. |
| Hardware IRQs | CPL0 PIT/PS2/INTx publish fixed-size state. PS/2 drains at most 64 controller bytes and uses 64-entry input queues. Input callbacks copy one validated record. This path can enter input or NIC IRQ leaves only. The smoke allocator checks that hard PIC handlers never allocate or free. |

For a user interrupt, HAL saves GPR and FPU state before enabling interrupts for
task policy. Page faults save CR2 first. A nested CPL0 reschedule IPI only
publishes its generation. Before IRET, HAL checks for a new generation and
retries policy when necessary. A fault or preemption handback captures a
concurrent request and acknowledges it after restoring execution state.
See [syscall entry and reschedule](irq-progress.md).

## Acceptance runs

QEMU 11.1.2 with KVM on 1 December 2026 used the normal test image profiles.
The runtime changes are in `286cf71`. General app dispatch is the next OP4
milestone, with `dispatch_cpus=1` throughout these runs.

| Suite | Evidence |
| --- | --- |
| `tools/test_execution_native.py --accel kvm --cpus 2 4 8` | All three boots and fixed-work tests passed. Each ran 32 TLB retarget rounds, remote CPL3 stop, live NX revocation, parked-sibling cancellation, shared backing retirement and 16 migrations. The 4/8-CPU runs also stopped multiple concurrent AP siblings. Each serial log contained the six expected boot-smoke user faults and clean VFS retirement. |
| `irq_progress_markers.json` | PIT progressed under both heap locks and under the active task/VM locks. AP IPI advanced inside the syscall, ACK followed HAL return, and GPR, SIMD, TLS and the syscall result survived. The idle AP observed the ready publication. |
| `gpu_scanout_markers.json` | At 1920×1080, all 2,160 staging chunks observed IF set and the Rust body recorded zero outer IRQ guards. HPET sampled 7,620 ns at assembly entry and 6,770 ns on final return. Shared scanout, hardware cursor, eviction and final DMA backing reclaim passed. These are guest-observed intervals on the measured path. |
| `m6_signal`, `futex`, `m6_ipc_fd` and `waitset` marker suites | Signal reached an unmasked sibling. Futex validation, bounded wake and final drain passed. IPC retried after descriptor rollback. WaitSet readiness, cancellation, timeouts, close/reuse and PTY regressions passed. |
| `net_live_markers.json` and USB tablet pointer suite | On E1000 the peer completed ARP, ICMP, DNS and TCP before and after supervised service restart. Stale packet authority returned EPIPE and HANGUP. With `qemu-xhci` plus `usb-tablet`, QMP absolute versions of the existing `pointer_markers.json` actions passed four corners, both buttons, modeset clamps and wheel input while the application slept. |
| `m6_installer_markers.json` and `m7_installer_virtio_markers.json` | Both emulated disks passed fault-injected partition rollback, installation, mount and clean fsck. Physical SATA and hardware-backed VirtIO validation are tracked in OP9. |
| `registry_production_markers.json` | The production kernel booted on 4 vCPUs and passed the native core, IPC and musl clock checks. The runtime log and linked image were checked for the absence of the feature-only syscall and framebuffer probes. |
| Host checks | IRQ generation, execution admission, registry access, parking, wait queues, scheduler queue, user mapping, IPC, PTY, PMM and network suites passed. The TLB harness completed 8,000 contended transactions and refused reclaim on a missing ACK. The storage harness passed all 21 recovery and DMA cases. |

## Implementation history

These entries record the evidence and limits at the time each change landed.

- [Fence exit publication through cleanup](op3-lifecycle.md):
  revoke unused execution admission, exclude wait/reap/replace during finalization,
  release fd/TLS/VM/HAL backing before publishing status, and keep private TLS
  cleanup idempotent without weakening public munmap. This does not stop a remote
  active executor or close the remote cancellation gate.

- Enable interrupts only after syscall scratch/FPU state and kernel stack are
  established, then close an IRQ-disabled return boundary after handler guards
  unwind. Ordinary reschedule IPI generations distinguish receipt from actual
  HAL handback; CPL0 IRQs and all NMIs return to their interrupted context.
  Native probes preserve syscall results, GPR/SIMD/TLS and lock exclusion.
  This does not authorize remote stop/cancel or reclamation.

- Bound framebuffer source validation to one-page scopes and source copies
  to 4 KiB per mapping pin, release the VM guard before scanout writes, and
  retain display owner/geometry through a separate access scope. Other syscall,
  driver and heap IRQ-off work remains open; see [present ownership](framebuffer-progress.md).

- Copy bulk input and fixed-length strings through page-aligned mapping
  scopes of at most 4 KiB; allocate owned output before mapping guards and parse
  UTF-8 afterward. Host checks reject allocator activity under the mapped guard
  and cover inter-chunk unmap/permission loss. Copyout, outer IRQ guards and heap
  latency remain separate open work. See [source-copy scope](user-copy-progress.md).

- Prepare poll and wait-set requests outside the outer IRQ guard and
  narrow attached IPC send to the capability/publication transaction. Preserve
  wait generation checks and preflighted reply writes. See
  [wait and IPC scope verification](wait-ipc-scopes.md).

- Remove the syscall-wide IRQ guard from file capability open/operations.
  Release the VFS namespace before opening on the pinned backend and check
  child grants with the parent pin in one task scope. Backend and mapping
  critical sections still need their own bounds.
  [Native and host checks](../verification/op3-filecap-elf-2026-11-21.json)

- Allocate and retire PTY ring storage outside the IRQ-safe table guard.
  Copy wrapped reads in two spans and limit PTY read scratch to the ring
  capacity. [Host and native checks](../verification/op3-pty-elf-2026-11-22.json)
- Reuse the prepared ring operations for anonymous pipes. Allocate backing
  outside the registry guard, recheck readers and capacity before publishing,
  and retire the final buffer after unlocking. Preserve pipe restart and EOF.
  [Pipe and interpreter checks](../verification/op3-pipe-handoff-2026-11-22.json)
- Move contiguous PMM allocation and rollback out of the heap free-list
  guard. Serialize growth attempts separately and reuse a newly freed block
  before publishing new backing. PMM search and growth coordination still
  need IRQ-off latency measurements.
  [Heap and DSO verification](../verification/op3-heap-dso-2026-11-22.json)
- Remove coarse `InterruptGuard` spans across display `set_mode`, thread/TLS
  teardown (`release_finished_thread`, `wait_thread`), `remove_waiter` pending
  drop, and wake/futex/signal notification loops so hardware polling, TLB
  invalidations, wake callbacks and drops run with IRQs enabled.
- Unify group cancellation (`cancel_group_and_notify`), fix `>32`-member
  wait-queue overflow without spurious unrelated wakes (`parking::cancel_waiters`),
  enable pre-HAL cancelled thread finalization (`begin_dispatched` /
  `retire_cancelled`), close the `create_user_thread` TLS leak on dead owner,
  and prevent cancelled `Lease::drop` re-enqueue (`execution_smoke.rs`).
- Retain VirtIO-GPU shared-frame pins through device ownership and unpin
  outside the display guards after fenced retirement or confirmed device reset.
  Reject malformed completions and keep backing pinned if reset is unconfirmed.
  Host and QEMU checks cover this path; physical-device DMA recovery is still open.
- Acquire and release display leases outside the task lock. Roll back the
  lease if handle publication fails and avoid reversing the display-access to
  user-mapping lock order during concurrent presentation and handle changes.
- Pin immutable shared frame lists in constant time for mappings and DMA.
  Detach the final object under the registry lock and release frames afterward.
  The boot probe checks that snapshot readers outlive the shared ID and delay
  PMM reclamation until the final snapshot is dropped.
- Allocate and zero shared backing before taking the task lock. Publish
  its ID and caller ownership together after revalidation. The smoke kernel
  checks interrupt state and the native VM suite checks size limits and 8 MiB
  allocation and reclamation.
- Detach the last shared backing during close, unmap, and mapping rollback.
  Reclaim it after the task guard restores the caller's interrupt state.
  Host probes cover cleanup after errors, reentry, and nested IRQ guards.
- Build the lazy-file protection plan from intersecting VMAs. Sparse
  anonymous ranges need no per-page planning under the task lock.
  The scale test protects and unmaps a sparse 1 TiB reservation.
- Walk range edits one leaf table at a time, pruning empty tables once
  per batch and reclaiming after acknowledged TLB invalidation. The AP
  probe checks that adjacent translations refresh with one NMI acknowledgement
  per active remote CPU for each leaf edit. Range-wide IRQ scopes remain open.
- Defer bulk `munmap` PMM releases until after task and address-space
  unlock. The detached frames carry their own reclamation lists after TLB
  acknowledgement, so retirement needs no heap allocation. The AP probe
  checks delayed table reclaim and the VM suite checks a dense 4 MiB unmap.
  Replacement mappings retain immediate reclaim so the same call can use it.
- Prepare copy-on-write frames before replacing borrowed PTEs during
  `mprotect`. Copy directly into the final frame and retain the old PTE on
  allocation failure. The file-mapping suite exercises real PMM exhaustion
  and retries the protection change after returning memory.
- Pin each CoW source across an IRQ-enabled allocation and copy. Recheck
  the cache reference and PTE under the task and address-space locks before
  installing the private frame. Retire file VMA metadata only after the range
  protection succeeds. Native checks cover pressure and hole rejection.
- Validate eager coverage by leaf-table runs between lazy VMAs, with the
  first hole ending validation. A mixed native range covers eager boundaries,
  untouched lazy pages, and strict hole rejection for unmap and protect.
- Install eager `PROT_NONE` and guard pages as non-present on the first
  PTE write. The mapping transaction skips the second protection walk and
  shootdowns. The native VM suite checks initial faults on both guards and
  eager `PROT_NONE`.
- Skip PTE writes and TLB shootdowns for unchanged range permissions.
  The AP probe checks that repeating protection preserves accessed bits and
  sends no remote invalidation, while an actual permission edit still does.
- Update anonymous lazy VMA permissions in place, reserving capacity only
  for newly split boundaries. The address-space probe checks that unchanged
  permissions leave one interval and a changed middle keeps both neighbors.
- Transfer a fault's page-cache reference only when it installs the PTE.
  A competing fault drops its own reference after releasing the task lock.
  The address-space probe checks duplicate installation and final unmap.
- Hold the file descriptor across lazy fault I/O and revalidate the mapping
  and file offset before publishing a PTE. The resource probe checks descriptor
  lifetime, a valid split, and rejection of a replacement at the same address.
- Reuse resident file pages when repeating `PROT_NONE` or restoring access.
  The file-mapping suite checks shared read access and private CoW after
  protection is restored, including ranges with initially untouched pages.
- Release the page-cache lock after detaching each OOM reclaim victim.
  The shrinker returns frames to PMM between scans, with no heap scratch.
- Make heap-growth reclaim skip a busy page cache. The boot probe holds
  the cache lock and verifies that a PMM backing shortage returns promptly.
- Scan fully occupied or free PMM bitmap bytes as units during contiguous
  allocation. Host coverage checks first-fit across mixed bytes and a
  DMA ceiling inside the final byte.
- Return unpublished heap backing in one PMM transaction using bitmap
  byte masks. Host and AP probes mix single-frame and contiguous release.
- Reserve free PMM runs by masking the edge bytes and filling the interior
  bytes under one lock. Host checks cover mixed boundaries, DMA ceilings and
  80,000 concurrent allocations and handbacks. Native PMM and heap workloads
  passed on 1/4/8-vCPU KVM.
- Read heap statistics in constant time under the allocator lock. Host
  tests check split, merge, rollback and concurrent allocation; the 4-vCPU
  KVM scale/OOM suite verifies recovery and normal system statistics.
- Stop a single CPL3 task on an AP with the ordinary reschedule IPI. The
  isolated boot probe covers remote kill, post-return parent wait, restored CR3,
  and reclaim of a shared page after the final reader. Group cancellation and
  the concurrent workload matrix remain open.
- Retry an outstanding reschedule ticket on a later stop notification. The
  AP probe reserves an undelivered request and verifies acknowledgement only
  after the stop returns through HAL.
- Revoke execute access on a live AP address space. The isolated CPL3
  probe warms the RX translation and gets a page fault after the BSP changes
  it to NX while the AP waits on a shared page.
- Retire the VirtIO-blk ring, metadata and data frames once the device
  confirms reset. An unconfirmed reset keeps them quarantined. Host fault
  tests cover both outcomes using the production transfer path.
- Keep a cancelled Ready task dispatchable for cleanup when cancellation
  races a completed HAL handback. The execution probe checks requeue after
  return and verifies that the next admission cannot enter HAL.
- Retire the old dispatch address-space pin after dropping the mapping
  guard and restoring the caller's interrupt state. CR3 and the CPU-local
  mapping pointer are published before the old root can be freed.
- Fence group exit when the main thread returns while a sibling still
  executes on another CPU. The last handback permits one cleanup owner, with
  status hidden through sibling cleanup and root release. Native probes run
  joinable and detached AP siblings alongside the BSP owner. Yield and park
  restore the caller's root before releasing the execution lease.
- Repeatedly migrate an isolated CPL3 task from AP to BSP after an
  acknowledged reschedule. The native matrix checks shared-page handoff,
  GPR/SIMD state, waitable exit and frame reclamation over 16 rounds.
- Detach group members one at a time without growing a retirement vector
  under the registry lock. Remove detached members' wait registrations
  directly and exercise the stale-registration case in the execution probe.
- Use bulk RAM copies in the validated user-copy scopes. Input remains
  page-bounded and output completes full-range preflight before the first
  write. Host coverage checks zero writes when the tail page is inaccessible.
- Run concurrent group exit on a shared root with up to three live AP
  siblings. Confirm every return and shared-frame retirement before consuming
  the owner status. The probe mixes joinable and detached siblings.
- Reject nested user entry while the outer HAL escape frame owns the
  CPU-local syscall context. The native syscall/IPI probe tries nested
  entry and verifies that the outer call resumes with its state intact.
- Measure outer Rust IRQ guards through a full 1920×1080 present and
  VirtIO-GPU publication. The 4-vCPU KVM smoke recorded 18,480 ns maximum
  and 11 PIT deliveries. See [framebuffer progress](framebuffer-progress.md).
- Keep software entropy generation and synchronous VirtIO-RNG request
  polling outside their own IRQ-masking guards. The timer uses try-lock
  and skips jitter sampling while the CSPRNG is busy. The 4-vCPU KVM native
  descriptor suite passed with VirtIO-RNG seeding and `getrandom` checks.
- Probe readiness through the same descriptor snapshot that matched the
  armed identity. A concurrent close/reuse can no longer redirect either
  WaitSet probe to the replacement descriptor. Host tests count one lookup
  per resumed interest. Native WaitSet and musl epoll passed on 4-vCPU KVM.
- Commit capability receive under the address-space pin and the verified
  IPC head, so a second consumer or a revoked output cannot cause stale or
  partial publication. Host tests cover both failures and the native file
  capability suite passed on 4-vCPU KVM.
- Commit received FDs under task → address space → IPC. The 4-vCPU KVM
  regression forces descriptor exhaustion after the first install and checks
  rollback, untouched output and successful retry of the same packet.
- Restore IF between attempts when an IRQ-enabled caller waits for a
  contended IRQ-safe lock. The native syscall probe waits for an AP lock owner
  that releases only after three BSP PIT deliveries, then checks IF is
  masked under the acquired guard and restored on release.
- Drain unread IPC attachments before normal group exit becomes visible.
  The native FD suite leaves the last VFS reference to an unlinked file in
  an unread packet and checks that no open descriptions survive exit.
- Keep detached capabilities owned through transfer. A refused direct
  transfer restores the original slot, and an unaccepted IPC duplicate
  retires after task unlock. Native checks cover a dead target and last
  shared-frame reclamation; host checks force rejection after duplication.
- Use the original descriptor snapshot for VFS read, write, stat, seek
  and truncate. Closed VFS descriptions cannot be reused on identifier wrap.
  The native VFS matrix covers descriptor and backend behavior on 4-vCPU KVM.
- Publish idle intent before the last ready-queue check and wake a remote
  idle CPU after enqueue unlock. The 4-vCPU KVM IRQ probe commits AP idle
  with its timer masked, then verifies the AP observes the BSP's new ready
  entry without creating an execution-stop ticket.
- Release owner task and shared signal state before selecting an unmasked
  sibling. This removes the inverse of thread → shared signal state.
  The native signal suite masks the owner, delivers to the sibling and checks
  the handler runs on that thread.
- Let task and registry guards manage their own IRQ state during lookup
  and revalidation. A contended task acquisition can now keep IRQs enabled
  up to the successful lock attempt. Host access and retirement tests and
  the 2/4/8-vCPU KVM execution matrix cover the changed scopes.
- Run syscall return policy with IRQs enabled. The final assembly boundary
  checks the CPU-local reschedule generation without locks and retries when a
  CPL0 IPI delivered a new request. Native IRQ progress and the host mailbox
  tests cover result preservation and handback acknowledgement.
- Defer deadline and network readiness wakeups from kernel-mode hardware
  IRQs to interruptible boundaries. Native terminal and E1000 network-service
  checks cover timer wakeups, packet readiness and service restart on 4-vCPU KVM.
- Keep VFS namespace, backend I/O and file-backed fault fill interruptible.
  Spawn releases the namespace before committing the child cwd. 4-vCPU
  KVM checks cover an actual dirty DunitFS commit with IF set, lazy file
  faults, cache invalidation, and CoW/OOM retry.
- Keep heap free-list search and growth, PMM allocation and page-cache
  bookkeeping interruptible. The native IRQ probe receives PIT ticks while
  holding both heap guards. Host PMM contention and native sparse VM/OOM
  recovery checks cover allocation, rollback and reclamation.
