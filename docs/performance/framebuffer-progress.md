# Framebuffer mapping scopes and interrupt progress

`fb_present` previously held the address-space IRQ-safe guard across validation,
every source read, every volatile VRAM write and backend publication. A full
1920×1080 image therefore kept its entire 8,294,400-byte transfer under the VM
pin. Enabling interrupts at syscall entry did not shorten that critical section.

The source is now prevalidated in one-page scopes, including pixels clipped
outside scanout. Each visible row is copied through a 4 KiB kernel stack buffer.
A fresh mapping guard validates and copies at most 4 KiB (at most two pages for
an unaligned source), then ends before volatile device writes. No user pointer
or unlocked physical source view escapes a mapping scope. Source validation is
still required again at each copy; an Arc alone does not pin a mapped frame.

An ordinary display access lock spans the presentation and serializes all pixel
writers, lease changes and modesets. Metadata is held only around snapshots and
backend publication, and never while entering a user mapping scope. The order is
access → bounded VM mapping; metadata is acquired separately under access. IRQ
and NMI paths do not acquire display access; CPL0 timer interrupts do not dispatch
another application. Exception and panic diagnostics use serial. These facts do
not enable concurrent AP application execution or replace the remaining OP3 gates.

The ABI still validates the entire supplied source range before any pixel copy.
A concurrent unmap after preflight can now return EFAULT after earlier chunks
reached scanout. Presentation does not promise transactional pixel contents;
callers must retain their source mappings until the syscall returns. Device
ownership and geometry remain stable until copying and publication finish.

Host tests in `kernel/tests/terminal_display.rs` compile the actual driver and
syscall adapter. They cover clipping, unaligned multi-chunk rows, inaccessible
clipped source pages, per-chunk revocation, copied pixel values, ownership and
mode/release exclusion. `tools/test_user_memory.py` separately checks mapping
permissions and final-reader lifetime. These are host transport tests.

With boot-smoke-tests only, a one-shot >=1 MiB successful present reports
`[FB-PRESENT] mapping_max_bytes=… chunks=… irq_enabled_chunks=… pit_ticks=…`.
The interval starts after acquiring display access. PIT ticks come from the
actual delivered interrupt counter, never HPET-derived elapsed time. The marker
is published after display/mapping guards end and only when a PIT interrupt was
observed. It is absent from production. Native results are recorded separately;
byte-bounded copies do not establish a universal elapsed IRQ-off latency budget,
KVM scaling or physical input-to-photon timing.

The [18 November receipts](../verification/multitrack-next-2026-11-18.json)
record the full GUI budget on 2-vCPU TCG and a real 1280×720 presentation with
1440 chunks, all 1440 observing IF enabled after source-pin release, maximum
4096 copied bytes per pin and one delivered PIT interrupt during the presentation.
The old full-frame code and new native evidence establish shorter memory scopes;
these scene runs do not provide a comparable before/after FPS benchmark.

The smoke kernel also measures outer Rust `InterruptGuard` intervals on the
presenting CPU from syscall adapter entry through backend publication. Each
interval includes IRQ-safe lock acquisition, nested guards and unlock until
the final IF restore. The HPET reads are inside the measured guard boundaries.
The measurement excludes the assembly entry and return boundary and time in
interrupt handlers. It requires a validated HPET and reports the first
successful frame of at least 1 MiB.

On 1 December, the 4-vCPU KVM VirtIO-GPU scanout suite measured 8,371 outer
guards during a 1920×1080 present with an observed maximum of 18,480 ns.
All 2,160 staging chunks observed IF enabled after the mapping pin ended and
11 PIT interrupts arrived during presentation. The same run verified cursor
commands, shared scanout fences, slot eviction and reattachment. This single
scene establishes an observed maximum for the sampled path.

The smoke build also samples a real `FbPresent` at the HAL boundary with the
validated HPET counter. The entry sample begins after `SWAPGS` and the initial
RAX save and ends just before `STI`. The return sample starts after `CLI` on the
last pass through the CPU-local reschedule check. The normal return samples
after FPU restore and before `POP RAX`, `SWAPGS` and `IRETQ`. The escape path
samples before its final `STI; RET`. These samples include the instrumentation
between counter reads and reflect the guest-observed timing of these spans.

The 4-vCPU KVM scanout suite observed 11,580 ns at entry and 6,690 ns on the
final return. The first full frame recorded 8,373 Rust guards with a maximum
of 26,130 ns, 2,160 of 2,160 interruptible chunk boundaries and 11 delivered
PIT interrupts. The suite exited successfully and reclaimed the final DMA
backing after the scanout lease ended.
