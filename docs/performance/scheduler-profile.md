# Scheduler contention and wakeup profile

The smoke kernel enables one window per boot through DebugLog selector 7.
Selector 8 ends the window and emits aggregate records. Production builds
compile out the sampler. Each CPU records completed HAL residency in local TSC
ticks, dispatches and task migrations. Residency includes syscalls and interrupts.
Queue sampling takes every sixteenth acquisition per CPU. The samples report
first-attempt collisions and bracket acquisition and release in local TSC ticks.
The brackets include probe and interrupt overhead.

The wake sample starts at the successful generation-checked Blocked → Ready
transition. The next HAL entry consumes it even if wake raced the preceding HAL
handback. Both timestamps use validated HPET so they can cross CPUs. Histograms
use doubling microsecond buckets. A deadline sample starts at the wake
transition, after timer delivery, so timer lateness is outside this interval.

## Shared ready queue baseline

QEMU 11.1.2 with KVM, BIOS/q35, 512 MiB, AMD Ryzen 5 5500. Each topology boots the
same smoke image and runs eight pthreads doing 1,048,576 checked additions with
1,024 yield calls per trial. Each mode runs one warmup, five timed repeats and 32
deadline checks. The span is measured from the start barrier to the last join.

| vCPU | Median without / with profile | Sampled queue collisions | Mean lock wait (TSC ticks) | Migrating dispatches | Wake p95 / p99 |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 15.06 / 15.74 ms | 0.00% | 77 | 0.0% | 512–1024 / 512–1024 µs |
| 2 | 15.20 / 15.60 ms | 0.73% | 84 | 47.4% | 64–128 / 64–128 µs |
| 4 | 14.85 / 15.39 ms | 1.68% | 104 | 75.4% | 32–64 / 64–128 µs |
| 8 | 18.15 / 18.58 ms | 1.39% | 109 | 85.1% | 32–64 / 64–128 µs |

Measured sampler overhead was 2.4–4.5%. The shared queue had a sampled depth
peak of eight and mean hold brackets of 99–148 TSC ticks. This workload
exposes frequent migration and low contention at the queue lock.
Cache-miss counters, registry/task lock contention and end-to-end GUI latency
are outside this measurement.

```sh
python3 tools/qemu_test.py --build --markers-file tools/scheduler_profile_markers.json \
  --accel kvm --cpus 4 --workdir build/scheduler-profile/4 \
  --performance-record build/scheduler-profile/4/metadata.json \
  --require-marker '[SMP-DISPATCH] dispatch_cpus=4' --timeout 200
python3 tools/scheduler_profile_report.py build/scheduler-profile/4/qemu-serial.full.log
```

Reuse the same image for the other topologies by omitting `--build`. The raw
logs, metadata, trials and per-CPU histograms for these runs are under
`build/op5-profile/final-{1,2,4,8}/`.

## Bounded wake and CPU locality preference

The scheduler retains one shared ready queue. Each selection considers at most
four entries and prefers a newly woken task, then a task last admitted on this
CPU. A displaced entry is protected from a second bypass in the same ready
interval. Refreshing its queue identity preserves that protection. Reordering
advances the queue generation so an idle CPU rechecks a concurrent change.
The dispatch lease still owns admission.

| vCPU | Median without profile, before → after | Migrating dispatches, before → after | Wake p99, before → after |
| ---: | ---: | ---: | ---: |
| 1 | 15.06 → 15.14 ms | 0.0 → 0.0% | 512–1024 → 512–1024 µs |
| 2 | 15.20 → 15.19 ms | 47.4 → 3.3% | 64–128 → 512–1024 µs |
| 4 | 14.85 → 14.91 ms | 75.4 → 34.8% | 64–128 → 64–128 µs |
| 8 | 18.15 → 17.59 ms | 85.1 → 63.4% | 64–128 → 32–64 µs |

The checked workload finished on all topologies. Migration is the CPU locality
proxy here. Sampled queue collisions remained below 4%. The two-vCPU wake tail
regressed in this run, so these samples establish neither consistent latency
gains nor GUI acceptance. The host queue test verifies the bounded preference,
generation checks, exclusion and 8,000 contended requeues.
Raw results are under `build/op5-policy/{1,2,4,8}/`.

## Idle and deadline checks

The AP timer stays armed across ready tasks and is masked before the AP enters
idle. The BSP retains its PIT for timekeeping fallback, preemption and deferred
device work. The idle handoff uses `STI; HLT` for callers with IF set, removing
the masked epilogue after wake. Callers that enter with IF clear recover that
state. The isolated AP wake test checks the actual caller IF after handback.

The wait queue tracks a lower bound for the next deadline. A tick preceding
that bound skips the registration scan. Deadline delivery preserves
generation-checked callbacks and leaves unrelated producer checkpoints alone.
Admission checks the absolute deadline under the registration lock, including
the case where a registration arrives after the timer takes its cutoff.

The full OP4 workload matrix passed on 1/2/4/8 KVM vCPUs after these changes.
The 4-vCPU IRQ test confirmed AP idle wake, deferred handback and preserved
user registers with `smp=off`. The 4-vCPU desktop test passed resize, reload and
client recycle at 512 MiB. The 4-vCPU scheduler benchmark passed the 32 deadline
checks and measured wake p99 in the 32–64 µs bucket. The three results and
scheduler samples are under `build/op5-regression/` and `build/op5-idle/4/`.

The kernel terminal now enters the same idle handoff after checking both input
queues. PS/2 interrupts record a wake if they race that check. In a five-second
idle sample on four KVM vCPUs, the BSP vCPU consumed 20 ms of host CPU time,
down from 4,990 ms with the polling loop. Each AP stayed below the 10 ms host
counter granularity in both runs. Injecting `help` after the final sample woke
the terminal and printed its command list. The host task-stat deltas, serial
and command lines are under `build/op5-idle/quiet{,-final}/`.

## Loaded GUI acceptance

Five KVM boots used the same production DWM image on four vCPUs, with QEMU
11.1.2, BIOS/q35, 512 MiB and 1920×1080 scanout. A 640×360 SDK window updated its
visible count on each key. Six independent CPU-bound background threads
checked a fixed-work sum in each batch. Every worker advanced during input
and every run published all 125 updates in order.

The host timer brackets QMP key injection through receipt of the client's
serial record after `FRAME_DONE`. The interval includes QMP and UART
overhead and the host's 1 ms marker poll. It ends at the acknowledged
publication. The first five keys warm up the scene, leaving 120 observations
per boot. The compositor's existing work counter measures each frame at
millisecond resolution, excluding time waiting for the next frame.

| Boot | p95 | p99 | Max compositor work (reported) |
| ---: | ---: | ---: | ---: |
| 1 | 26.52 ms | 36.33 ms | 9 ms |
| 2 | 23.68 ms | 37.26 ms | 12 ms |
| 3 | 27.78 ms | 40.46 ms | 12 ms |
| 4 | 28.72 ms | 36.28 ms | 9 ms |
| 5 | 28.82 ms | 39.54 ms | 14 ms |

All five boots met the OP0 target of p95 ≤ 33 ms, p99 ≤ 50 ms and frame work
below 16.67 ms in this scene. The complete OP0 reference matrix and physical
scanout measurements remain open.

```sh
python3 tools/scheduler_gui_profile.py --cpus 4 --output build/performance/op5-gui
```

Repeat with `--reuse-image` and a new output directory. The five final reports,
per-key records, serial logs and image provenance are in
`build/op5-loaded-gui/final-{first,second,third,fourth,fifth}/`.
