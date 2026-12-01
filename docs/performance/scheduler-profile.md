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
