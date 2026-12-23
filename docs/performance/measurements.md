# Performance measurements

These records describe the single-dispatch-CPU baseline from before OP4.
They document correctness and workload measurements for that configuration.
The [OP4 report](smp.md#op4-verification) records later SMP results, and the
[performance roadmap](../../DUNIT_OS_PERFORMANCE_ROADMAP.md) tracks remaining
measurement and regression work. See [GUI performance](gui-performance.md)
for the desktop experiments.

## Measurement contract

Every comparison must preserve work counts, checksums/state assertions, marker
budgets, source/image identity, toolchain/profile, configurations and host setup.
Metadata distinguishes requested/emulated CPUs from online/kernel dispatch CPUs,
actual accelerator, clocksource resolution from event source, QEMU command/version,
host affinity/quota and source status/hashes. Unmeasured CPU time/RSS/scanout stays
null; emulator CPU count is never application concurrency evidence.

GUI stream completion uses host wall time from QMP injection to the final serial
completion marker, including approximately 20 ms polling resolution. It is not
per-event or physical scanout latency. Five samples cannot establish p95/p99 tail
guarantees. Aggregate client/server stages include UP scheduling; different
profiler windows are not paired exclusive CPU measurements.

Historical PIT clock values have 10 ms resolution and undercount IRQ-masked
framebuffer/serial work. Zero means below resolution. One-tick shifts, shared
TCG host noise and environment restarts do not establish speedup. Old whole-loop
`frame ~N ms` includes pacing/sleep and is not compositor CPU cost. Host wall time
is the primary comparison for those historical GUI scenes.

The current clocksource validates ACPI RSDP/RSDT/XSDT/HPET checksums, table bounds,
memory GAS/alignment, 64-bit width, period and counter progress. Firmware aliases
retain cache attributes and are retired; the permanent HPET device mapping is
published before AP startup. Missing/invalid/32-bit/stuck HPET falls back to PIT.
There is no guessed device address or unvalidated cross-CPU TSC arithmetic.

Wide saturating HPET conversion supplies monotonic nanoseconds even with IRQs
masked. Wait deadlines use the same absolute clock. The 100 Hz BSP PIT and,
with HPET, active AP preemption interrupts sample those deadlines. QEMU HPET's
advertised 10 ns counter period describes clock resolution. Native checks prove
at least 2 ms IRQ-off progress with unchanged PIT delivery count and bracket
actual AP IPI counter reads with BSP reads. `-machine hpet=off` exercises the
10 ms PIT fallback. Clock changes invalidate direct guest-time comparisons
with older PIT series. [Deadline behavior](op2.md)

## UP baseline

The 11 November [OP0 baseline](op0-up-baseline.json) uses one requested/emulated
CPU, QEMU TCG, 512 MiB, software 1920×1080 display and a 640×360 GUI fixture.
No usable KVM was available. One warmup plus five measured trials retain exact
24-detent/character results, selection/undo assertions and the separate wheel
burst. Fixture compilation uses production size-oriented fat-LTO/z settings.

| GUI stream | Median host completion ms |
| --- | ---: |
| 24 wheel detents | 1019.36 |
| 24 short-field characters | 721.33 |
| 24 long-field characters | 1954.46 |
| Drag selection | 273.06 |

Native TCC CPU scenes use exactly 4,194,304 work units and checksum
9,007,160,971,231,232 with 1/2/4/8 pthread workers, including creation/join.
One warmup and five trials per scene gave coarse PIT medians 40/50/50/50 ms;
allocator and MemFS I/O medians were 230/30 ms with touched/read bytes and final
resource cleanup verified. Every worker still executes on the UP scheduler.

The baseline exposed the 128 MiB ESP budget. Section GC keeps linker-script roots;
later explicit GOT placement before NOLOAD BSS prevents a file-backed zero-fill
hole. The ELF check rejects PROGBITS BSS or oversized file-backed LOAD segments.
The earlier kernel was 6,129,736 bytes after GC; the bring-up build was 3,603,768
bytes, with 2,539,672 BSS bytes and a 455,336-file/2,998,424-memory-byte data LOAD.
These are different builds and footprint observations, not runtime speedups.
No applications were removed or ESP enlarged. [Bring-up data](smp-bringup.json)
records the later layout checks.

## IPC baseline

The subsequent [wait/clock/IPC receipt](progress-foundation.json) adds the OP0 IPC
microbenchmark missing from the initial baseline. `assets/tcc/performance_ipc.c`
is compiled by TCC inside Dunit; two separately spawned processes exchange
authenticated packets. One warmup plus five measured trials each verify 1,000
round trips, 64,000 bytes, sender identity, sequence/payload/checksum and child
exit. Checksums are validated per trial; the report rejects incomplete work.

Median elapsed time per round trip was 68,616.11 ns on the smoke image and
67,533.45 ns on production, calculated from complete fixed-work trials with HPET.
These are UP round-trip observations, not per-packet tails, parallel scheduling
or input latency. Each JSON record is emitted in one write. A stable KVM platform,
per-event latency/accounting and the remaining workload matrix are still open.

## Historical comparisons

Three ownership changes retain coarse before/after fixed-work series. Each uses
one vCPU, TCG, 512 MiB, one warmup plus five measured trials, identical work and
checksums in all 36 records. The before image hash is checked against its earlier
committed receipt rather than inferred from an already edited worktree.

| Scene | Queue before/after ms | Dispatch before/after ms | Registry before/after ms |
| --- | ---: | ---: | ---: |
| CPU, 1 worker | 50 / 50 | 50 / 40 | 50 / 50 |
| CPU, 2 workers | 50 / 50 | 60 / 50 | 40 / 40 |
| CPU, 4 workers | 60 / 50 | 50 / 50 | 50 / 50 |
| CPU, 8 workers | 50 / 50 | 60 / 50 | 50 / 50 |
| Allocator | 240 / 230 | 280 / 240 | 260 / 230 |
| MemFS I/O | 30 / 30 | 30 / 30 | 30 / 30 |

[Queue records](scheduler-queue.json), [dispatch records](dispatch-ownership.json)
and [registry records](process-registry.json) preserve provenance and trials.
Registry runs span a host restart. PIT quantization/IRQ-off undercount and TCG
noise prevent a speedup or scheduling-tail conclusion. Whole test invocation
times in ownership receipts are correctness run durations, not syscall latency.

Failed setup/test attempts stay in their receipts. The latest PTY boot initially
used an outdated PIT-only clock budget; the actual q35 HPET/PIT-event selection
was then asserted with every other boot requirement retained. The earlier task
scope signal fixture initially assumed blocking wait; it was corrected to yield
and retry EAGAIN while preserving signal/exit assertions. Neither failure is
turned into a passing performance sample.

## Reproduction

OS builds and native tests use the existing tools/qemu_test.py harness through
these focused wrappers. Serialize builds/VMs sharing build artifacts and QMP.
Use each receipt's source/image/configuration for a historical reproduction;
running current sources produces a new series.

```sh
python3 tools/performance_baseline.py --output build/performance/up-baseline --accel tcg --cpus 1
python3 tools/test_smp_boot.py
python3 tools/test_pmm_smp.py --cpus 1 4 8 --accel tcg
python3 tools/test_process_resources.py --cpus 4 --accel tcg
python3 tools/test_process_registry.py --cpus 1 4 8 --accel tcg
python3 tools/test_execution_native.py --reuse-image --cpus 1 2 4 8 --accel tcg
python3 tools/test_clock_native.py --reuse-image --cpus 1 4 8 --accel tcg
python3 tools/test_tlb_native.py --reuse-image --cpus 1 4 8 --accel tcg
python3 tools/test_smp_dispatch.py
python3 tools/ipc_performance_report.py build/qemu-serial.full.log
```

To estimate between-boot variation for the OP0 fixed-work and input scenes,
use a fresh output directory and hold the host configuration and affinity fixed.

```sh
python3 tools/performance_baseline.py --boots 5 --accel kvm --cpus 4 \
  --output build/performance/op0-kvm-4
```

The first boot builds the fixture image and the rest reuse it. Pass
`--reuse-image` to use a compatible fixture image from the first boot onward.
Each `boot-NN` directory retains the marker contract, metadata, timing and
serial logs, and individual `baseline.json`. The series checks marker results,
SDK frame completions, fixture and image identity, requested/emulated/online/
dispatch CPU counts, and unchanged host, guest and clock settings.
`series.json` reports the range and median absolute deviation across the
per-boot medians after excluding fixture warmups, plus one wheel burst per
boot. The readiness timer starts immediately before launching QEMU and ends
when the harness sees the ready marker. Each iteration
starts a fresh guest with the current host cache state. Run TCG separately with
`--accel tcg` and a new output directory. To reprocess saved logs, use
`--report-only` with the original output path, boot count, accelerator and CPU
count.

Host contracts cover actual guards, process access, execution ownership, scheduler
and wake queues, parking, PMM, futex/UserWord, IPC, clock, TLB, user memory, PTY and
QMP transport using their tools/test_*.py entry points. Native production marker
budgets separately forbid boot-only proof callbacks. DunitFS persistence checks
use prepare/verify boots on the same disposable image, preserving disk contents.

A terminal-image GUI adapter retains the complete original actions and marker
budgets, attaching actions to explicit compositor launch:

```python
import json
from pathlib import Path
m = json.loads(Path("tools/gui_smoke_markers.json").read_text())
m["run"]["command_actions"] = {"exec /app/gui_server": m["run"].pop("actions")}
m["run"]["config"] = "limine_test_terminal.conf"
m["run"]["cmd"] = ["exec /app/gui_server"]
Path("build/performance/gui-markers.json").parent.mkdir(parents=True, exist_ok=True)
Path("build/performance/gui-markers.json").write_text(json.dumps(m))
```

Pass that manifest to qemu_test.py. The same harness supports QMP Unix sockets or
`--qmp-transport stdio` nonblocking pipes with bounded partial writes, fragmented
replies and event handling; stderr is retained per workdir. The pipe transport
supports hosts that disallow socket creation without introducing another runner.
Raw images/logs/screenshots stay in build artifacts; committed JSON receipts
remain the durable measurement record.

## Integrated OP0 and OP9 reference

```sh
python3 tools/performance_reference.py --output build/performance/reference-kvm \
  --host-cpus 0,1,2,3,4,5,6,7 --scene cpu-dispatch --scene desktop-loaded \
  --desktop-clients 2 --vcpus 4 --boots 5
python3 tools/performance_reference.py --output build/performance/reference-tcg \
  --accel tcg --host-cpus 0,1,2,3,4,5,6,7 --scene cpu-dispatch --boots 1
```

Pass `--plan` to inspect the commands and repeat `--scene` to run selected
rows. Replace the sample CPU IDs with the machine's documented core and SMT
placement. The KVM reference uses five cold boots per CPU topology and desktop
mode. It runs the existing wrappers serially. Input ISOs supplied on the command
line are copied before the first build. The runner checks their hashes against
every corresponding boot, verifies vCPU topology and configured affinity, and
keeps separate artifacts for each boot and accelerator. For supplied images the
profile is a caller declaration. The DWM cadence wrapper verifies the profile
contents as well.
[Reference runner](../../tools/performance_reference.py)

`reference.json` indexes each wrapper's command, marker verdict, ISO and raw
files. It contains the KVM CPU speedup checks for the 1/2/4/8-vCPU matrix and
the 1080p loaded input checks on four vCPUs. The loaded desktop boots in
alternating pairs with one identical ISO and two configuration files. It
retains the host input-to-FrameDone samples with profiling enabled and disabled,
as well as exact compositor work maxima and cadence histograms when enabled.
Run the calibrated drag scenes separately: 1080p requires
`--max-late-work-percent` and `--max-long-gap-percent`; 1440p requires
`--max-work-p95-ms` and `--max-long-gap-percent`. The drag compares guest
publications with the configured 16 ms period.

The KVM `deadline-xapic` and `deadline-x2apic` rows each require exactly the
eight planned BIOS/UEFI, HPET/PIT and 1/4-vCPU boots. The reference runner
replays the deadline fixture's readiness/phase marker, ordered trial, worker
and cleanup checks from retained serial and metadata, then compares the typed results
with the wrapper's `results.json`. Idle PIT/LAPIC counts and quiet/loaded
wake overshoot (nearest-rank p95 and max, excluding trial zero) are descriptive.
This replay checks recorded evidence; it does not create new measurements,
attest an archive or enforce an additional numeric budget.

`pass` (exit 0) covers only the selected scenes and their applicable gates,
not the entire OP9 matrix. A failed workload or numeric limit is `fail`
(exit 1). A valid characterization with unavailable KVM budgets is
`incomplete` (exit 2); the manifest keeps the metrics, raw artifacts and
per-scene reason. This includes `--desktop-clients 1` for the loaded scene
and omitting either resolution-specific drag limit. TCG correctness runs
with no numeric budget remain valid for their selected scope.
[Loaded input fixture](../../tools/scheduler_gui_profile.py)

## DWM cadence on KVM

The 6 December 2026 UTC reference uses the DWM release composition, 1920×1080
Bochs scanout, a 16 ms configured frame interval and the standard blur and
animation settings. A Ryzen 5 5500 ran four KVM vCPUs with QEMU 11.1.4, 512 MiB
and host affinity 0–5. Guest HPET reported 10 ns resolution and PIT events at
100 Hz. Each of the five reference boots starts with a startup profile and a
settled idle window of 128 iterations. The script then launches Calculator,
Files and Terminal and drives a fixed 816-step horizontal drag with all three
visible. Calculator moves by 288 pixels. A keypad patch must match at the new
position and be absent at the old one. The first report can retain one input
loss flag from startup. Subsequent reports require zero loss.

```sh
taskset -c 0-5 python3 tools/dwm_cadence.py --output build/performance/dwm-cadence
```

The first boot builds a DWM image with performance diagnostics enabled and
validates the live and installer profiles. Subsequent boots reuse the same
bytes. Supply `--iso` with that image to repeat the scene. Each run retains
metadata, serial, screenshots and histograms. During the drag, reports with
128 iterations, at least 128 pointer records and at least 64 adjacent frame
gaps supply the active frame sample. The host input injection duration is
recorded separately. The idle window published 6 out of 128 iterations in
every boot. [Runner](../../tools/dwm_cadence.py) · [Raw measurements](op0-desktop-kvm-2026-12-06.json)

| Series | Work p95 per boot (ms) | Publication gap p95 per boot (ms) | Median share of work over 16 ms |
| --- | --- | --- | ---: |
| Reference renderer | 17, 17, 17, 17, 17 | 29, 29, 29, 18, 29 | 87.2% |
| Vertical blur loop experiment | 17, 17, 17, 17, 17 | 35, 34, 35, 35, 34 | 73.4% |

Percentiles use nearest rank over the histogram buckets and report the whole
millisecond upper bound. Reference composition averaged approximately 15 ms
per published frame in the active windows. Full-screen redraws dominated the
drag. The experimental blur loop fused each output with the corresponding
rolling sum update. Both series had identical pixels over a 660×320 region
covering the client stack before and after the drag. Publication tails grew
consistently in the experiment, so the reference renderer was retained.

WaitSet parking rounds timeouts to 100 Hz ticks. A small change in compositor
work near the 16 ms deadline can change whether a frame waits for a timer
tick. The active-window counts and these timings apply to the tested guest.
Physical scanout and several clients publishing simultaneously remain
unmeasured in this scene. [WaitSet timer conversion](../../kernel/src/process/parking.rs)

## 9 December 2026 reference measurements

The Ryzen 5 5600 reference used QEMU 11.1.4 q35/KVM with 512 MiB. The
launcher ran on host CPUs 0–5 and the four desktop vCPUs were pinned to
0–3. Five boots of the pipeline fixture checked identical input outcomes,
frame acknowledgements, fixed pthread work, allocator and MemFS operations.
The medians of the per-boot stream medians were 719.26 ms for wheel,
706.09 ms for short-field edits, 725.78 ms for long-field edits and
193.06 ms for drag selection. The harness's input pacing and serial polling
contribute to these stream durations.
[Pipeline samples and dispersion](../../build/performance/finish/reference-desktop/baseline/run/series.json)

### Loaded input and profiling

Five alternating on/off pairs used the same ISO and six runnable background
workers. The first five input events of each boot were warmup. Each timed
keypress waited for the client's exact numbered FrameDone acknowledgement.
Nearest rank over 600 samples per mode gives the pooled tails below.

| Diagnostics | p50 (ms) | p95 (ms) | p99 (ms) | p95 across boots (ms) |
| --- | ---: | ---: | ---: | ---: |
| Off | 19.99 | 28.43 | 35.87 | 24.41–28.68 |
| On | 19.99 | 28.51 | 38.63 | 23.22–29.06 |

The median p95 difference within pairs was +0.37 ms, with differences from
−4.22 to +3.32 ms. The spread leaves the overhead on p95 inconclusive.
The exact maximum compositor work time was 14.956 ms with diagnostics on.
Both profiles fell below the 33 ms p95 and 50 ms p99 reference ceilings
in this one-client characterization. It does not qualify the two-client
numerical budget. Diagnostics retained the work and publication-gap
histograms and queue high-water and loss
counters over the reported windows. The work maximum includes the
compositor's elapsed frame stages. Physical scanout timing remains open.
[Paired samples and gate results](../../build/performance/finish/reference-desktop/reference.json)

### Two publishing clients

`--scene desktop-loaded --desktop-clients 2` adds a 320×200 client that
publishes 240 changing frames. The primary still verifies all 125
keypresses and six background workers. Each boot requires ordered peer
FrameDone checkpoints in all three parts of the 120 measured keypresses.
All ten boots passed the client, overlap and frame-count assertions.
Each of the five profiling pairs used the same image.

| Diagnostics | Samples | p50 (ms) | p95 (ms) | p99 (ms) | p95 across boots (ms) |
| --- | ---: | ---: | ---: | ---: | ---: |
| Off | 600 | 59.70 | 60.79 | 62.24 | 60.21–61.18 |
| On | 600 | 59.97 | 62.33 | 69.70 | 60.45–66.06 |

The baseline exceeded the 33 ms p95 and 50 ms p99 ceilings with both profiles.
Maximum compositor work was 9.764 ms. In a representative steady window,
128 iterations spent 92 ms in work and 3,694 ms in frame waits and processed
64 keypresses. That is about 59 ms per key in the window, consistent with
the measured median. Key routing took place at the beginning of a frame and
FrameDone followed publication. Continuous presentation waited on its frame
deadline, which the baseline scheduler rounded to 100 Hz ticks. The trace leaves
individual wake-dispatch time unresolved.
[Failed timing gates and raw samples](../../build/performance/finish/reference-desktop-pair/reference.json),
[frame wait](../../userspace/system_apps/gui_server/src/frame_runtime.rs),
[pacing policy](../../userspace/system_apps/gui_server/src/frame_pacing.rs)

#### Absolute deadlines and early keyboard service

The follow-up used the same 125 keypresses, 240 peer publications and six
background workers on the pinned four-vCPU KVM reference. The kernel checked
absolute deadlines on PIT ticks and on active AP timer interrupts with HPET.
The compositor could route keyboard input while waiting after a published
frame. The input pass ran the ordinary focus path, then kept the original
presentation deadline and counted its work in the following frame.

Each row pools 600 samples across five fresh boots. Both candidates passed
the key, peer and worker checks in all boots.

| Early keyboard checks | Diagnostics | p95 / p99 (ms) | Boot p95 range (ms) | Max work (ms) |
| --- | --- | ---: | ---: | ---: |
| IPC wakes and half period | Off | 31.96 / 39.15 | 29.44–32.67 | — |
| IPC wakes and half period | On | 39.38 / 41.27 | 31.64–40.40 | 9.93 |
| IPC wakes, quarter and half period | Off | 35.33 / 37.17 | 31.20–36.24 | — |
| IPC wakes, quarter and half period | On | 35.67 / 40.28 | 31.68–36.10 | 19.44 |

Both series met the p99 ceiling. The half-period series missed the p95
ceiling with diagnostics on. The two-check series missed p95 in both modes
and exceeded the compositor work ceiling.
[Half-period series](../../build/performance/roadmap-next/reference-2clients-ap/reference.json),
[Two-check series](../../build/performance/roadmap-next/reference-2clients-two-checks/reference.json)

The original SDK returned from each draw after FrameDone and a separate
DestroyBuffer acknowledgement for the previous backing. One diagnostic
boot sampled the 125 primary draws and emitted the SDK counters after the
timed scene. Over the last 120 draws, the p95 stages were 9.74 ms in
import/attach, 14.17 ms waiting for FrameDone, and 9.42 ms in retirement.
The end-to-end percentiles come from the corresponding host QMP timings.
[Diagnostic serial and timing](../../build/performance/roadmap-next/2client-sdk-stages/)

#### Reused SDK buffer imports

The SDK now keeps two same-size imported backings and reattaches an
available buffer after the matching BufferRelease. Each draw still waits
for its FrameDone. On resize, the SDK destroys the unused old-size import
after acknowledging the configure. The visible old-size buffer retires
after its replacement and release. This series retained the half-period
keyboard check and used the original two-client workload.
[SDK buffer lifetime](../sdk/layout-window.md), [gui-v1 ownership](../../protocols/gui-v1/README.md#buffer-ownership)

| Diagnostics | Samples | p50 (ms) | p95 (ms) | p99 (ms) | Boot p95 range (ms) |
| --- | ---: | ---: | ---: | ---: | ---: |
| Off | 600 | 20.01 | 26.40 | 31.21 | 24.01–28.98 |
| On | 600 | 20.08 | 27.49 | 39.37 | 24.47–29.73 |

All ten boots verified every key and peer frame checkpoint. Both modes
passed the 33 ms and 50 ms input latency gates. The highest compositor work
sample was 21.650 ms, above the 16.67 ms ceiling. The 21.650 ms and 20.365 ms
maxima came from the first 128-frame window of two profiled boots, each
with 49 pointer records during startup and focus setup. The following
windows met the work ceiling. The aggregate window counters leave the
individual slow-frame stages unresolved.
[Five paired boots and all numeric checks](../../build/performance/roadmap-next/reference-2clients-import-reuse/reference.json)

A single control boot kept absolute timers and reused imports and
serviced the keyboard at the ordinary frame boundary. With diagnostics
enabled it measured 46.18 ms p95, 51.72 ms p99 and 9.30 ms maximum work.
The measured reference retains the half-period input check.
[Control boot](../../build/performance/roadmap-next/2client-timer-and-reuse-control/latency.json)

The final source passed SDK resize recovery and placement, keyboard focus
and legacy input, and serial/parallel raster pixel parity and cleanup in
KVM. One 1080p drag regression matched the reference Calculator and
window-stack pixel hashes. The idle window published 6/128 passes. During
drag, 24.48% of work samples exceeded 16 ms and zero publication gaps
exceeded 32 ms. The reference ceilings are 40% and 15%.
[Resize](../../build/performance/roadmap-next/final-sdk-resize/qemu-serial.full.log),
[focus](../../build/performance/roadmap-next/final-sdk-lifecycle/qemu-serial.full.log),
[raster](../../build/performance/roadmap-next/final-sdk-raster/qemu-serial.full.log),
[1080p drag and pixel hashes](../../build/performance/roadmap-next/final-dwm-1080/series.json)

#### First-frame work and exact compositing

The 10 December follow-up records the stage durations of each profiling
window's longest frame. It separates present time from composition and adds
the early input pass once. IPC served while waiting remains outside the work
sample. One of three diagnostic boots measured 19.369 ms in its first frame,
including 16.260 ms in composition and 2.979 ms in presentation. The other
two maxima were 8.819 and 9.231 ms. Stage durations are elapsed times and
include any scheduling delay within each interval.
[Three diagnostic boots](../../build/performance/roadmap-dec10/op9/)

Two diagnostic boots also ran the startup resize self-test on an ordinary
launch and waited for a client that was waiting for keyboard input. The
startup resize now runs only under the configured self-test. The reference
rejects the probe during its ordinary launch, preserving the intended client
sizes. One corrected-startup control boot measured 25.33 ms p95, 33.86 ms
p99 and 9.319 ms maximum work.
[Startup control](../../build/performance/roadmap-dec10/op9/startup-control/latency.json)

Same-size window fades now blend clipped rows directly. Rounded panel masks
copy the opaque spans of the blurred backdrop and compute the existing
coverage at their corners. Host comparisons matched all 36,928 window
cases and 16,464 clipped panel cases pixel for pixel.
[Window painting](../../userspace/system_apps/gui_server/src/window_painter.rs),
[Panel painting](../../userspace/system_apps/gui_server/src/shell_runtime.rs)

Five alternating pairs on one KVM image verified all 125 keypresses, all
240 peer frames and continued publication across the measured inputs in
each boot. The numeric limits remain 33 ms p95, 50 ms p99 and 16.67 ms
maximum compositor work.

| Diagnostics | Samples | p95 (ms) | p99 (ms) | Maximum work (ms) |
| --- | ---: | ---: | ---: | ---: |
| Off | 600 | 25.32 | 29.61 | — |
| On | 600 | 27.35 | 31.56 | 8.744 |

The final series passed all three limits. The corrected-startup control
has one boot and supplies a check of the normal path.
[Final paired reference](../../build/performance/roadmap-dec10/op9/reference/reference.json)

The full GUI self-test retained its 320×160 resize and passed the boot
markers. A separate 1080p drag boot matched the reference Calculator and
window-stack pixel hashes. Late work covered 2.60% of the measured samples
and zero publication gaps exceeded 32 ms.
[GUI self-test](../../build/performance/roadmap-dec10/op9/legacy-self-test/qemu-serial.full.log),
[1080p pixels and cadence](../../build/performance/roadmap-dec10/op9/drag-1080/series.json)

### Window drag and exact rounded corners

All fifteen 1080p boots used the same Bochs display mode, xAPIC, default
effects and 816 motion injections. The Calculator keypad hash, both client
stack patches and the 288-pixel displacement matched in every boot. Each
idle window published 6 of 128 iterations. The ceilings of 40% work over
16 ms and 15% publication gaps over 32 ms were set before the watchdog
candidate run, using the maxima of the five preceding baseline boots and
allowing headroom. The shadow change kept those ceilings.

| Five-boot series | Work p95 upper bound (ms) | Publication-gap p95 upper bound (ms) | Max share over 16 ms | Max gap share over 32 ms |
| --- | ---: | ---: | ---: | ---: |
| Before the watchdog | 17–18 | 34 | 35.16% | 12.00% |
| Watchdog candidate | 18 | 34–35 | 45.70% | 16.13% |
| Rounded-corner shortcut | 17 | 33–34 | 17.19% | 13.89% |

The 1080p watchdog candidate exceeded both ceilings. The subsequent change
uses the nearest and farthest of the original 16 supersamples to identify
fully covered and empty corner pixels. Partial arcs still use the original
coverage calculation. The old and new functions agreed on 10,195,647 tested
positions across radii, coordinates and corner masks. Median compose time
per publication in the qualifying drag windows changed from 14.87 to
14.18 ms. All five boots met both ceilings. Each series reports its eligible
128-frame windows, per-boot counts, exact maxima, image hash and pixel hashes.
[Coverage code](../../runtime/dunit-render/src/raster.rs),
[before](../../build/performance/finish/dwm-before-watchdog/series.json),
[watchdog comparison](../../build/performance/finish/reference-dwm1080/reference.json),
[shadow candidate](../../build/performance/finish/reference-dwm1080-arc/reference.json)

```sh
python3 tools/performance_reference.py --output build/performance/drag-1080 \
  --host-cpus 0,1,2,3,4,5 --scene dwm-1080 --dwm-apic-mode xapic \
  --max-late-work-percent 40 --max-long-gap-percent 15
```

Five 2560×1440 calibration boots with the watchdog candidate gave 19–20 ms
work and publication-gap p95 upper bounds, with zero gaps over 32 ms. The
subsequent five-boot shadow candidate used a 21 ms work p95 ceiling and a
2% ceiling on gaps over 32 ms, chosen from the calibration before its run.
Work and publication-gap p95 upper bounds were both 19 ms in every boot.
The qualifying windows retained zero gaps over 32 ms and the pixel hashes
matched the calibration across all ten boots. The configured 16 ms period
still measures late work for this mode, which occurred in 98.18–99.22% of
the candidate's qualifying samples.
[1440p calibration](../../build/performance/finish/reference-desktop/dwm-1440/run/series.json),
[1440p candidate and budget](../../build/performance/finish/reference-dwm1440-arc/reference.json)

```sh
python3 tools/performance_reference.py --output build/performance/drag-1440 \
  --host-cpus 0,1,2,3,4,5 --scene dwm-1440 --dwm-apic-mode xapic \
  --max-work-p95-ms 21 --max-long-gap-percent 2
```

### Raster and VirtIO-GPU

The sixteen-frame software fixture used the same ISO on one and four vCPUs
and verified checksum `3693560208944190779`. On four vCPUs, two raster lanes
changed median raster time from 208.10 to 104.11 ms. Publication grew from
88.00 to 202.09 ms, with FrameDone accounting for 75.36 and 191.06 ms within
those intervals. On one vCPU raster medians were 197.97 and 198.20 ms. The
profile retains the wait intervals and the checked frame and worker teardown.
[Raster timings](../../build/performance/finish/reference-desktop/reference.json)

The separate VirtIO-GPU run passed cursorq, ordinary copy, shared-buffer
flip, eviction/reattach and backing retirement after the last DMA read. It
observed IF enabled in all 2,160 staging chunks. The first launch found no
VirtIO-VGA device in the host QEMU installation. The retry supplied the
matching distro modules from an extracted, checksum-verified local copy.
[GPU regression output](../../build/performance/finish/reference-gpu-modules/reference.json),
[local module package hashes](../../build/performance/finish/qemu-display-modules/packages.txt)
