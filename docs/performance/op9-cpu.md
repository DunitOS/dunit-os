# OP9 CPU scaling, cold boot and terminal idle

## Work and timing

The fixed-work scene runs eight pthreads at every topology. Each thread
checks the sum of a distinct range of 16,777,216 integer iterations, for
134,217,728 iterations per trial. The independent-job scene runs one job
of the same size per dispatch CPU. The group time covers barrier release,
worker computation and joins. Thread creation and serial output occur
outside that interval. Every boot retains one warmup and five measured
trials per scene. [Guest fixture](../../assets/tcc/smp_scaling.c)

Smoke workers sample the dispatch CPU before and after each half of their
range. The verifier checks the lane checksums and timestamps, validates
every sampled CPU against the boot topology, and checks that both scenes
reach every dispatch CPU in the measured trials. The reported overlap
counts distinct CPUs in intersecting work intervals with matching endpoint
CPU IDs. Migration counts are observed changes between consecutive
samples. Preemption can occur inside either of the two sampled intervals
per worker. Production runs the same arithmetic and checksums with the
smoke CPU probes disabled. [Matrix driver](../../tools/smp_scaling_bench.py)

## Boot and idle

QEMU reports its vCPU thread IDs through QMP. The runner assigns each vCPU
a distinct allowed host CPU and verifies its affinity in the idle sample.
The cold-boot interval begins immediately before spawning QEMU and ends
when the harness sees the terminal-ready serial marker. Image hashing
and metadata collection finish before this interval. QMP setup and
marker polling occur within it. A two-second settle precedes the
five-second input-free idle window. Linux `schedstat` supplies the
scheduled runtime of each vCPU thread.
Host emulator I/O threads and energy use are outside that measurement.
[QEMU harness](../../tools/qemu_test.py),
[Host measurements](../../tools/performance_metadata.py)

The guest IRQ sample is a separate, 1,003 ms absolute WaitSet sleep.
It records delivered BSP PIT and per-CPU LAPIC timer interrupts, validates
the elapsed token, and checks for early or missed wakes. The run then
verifies readiness and exercises the CPU workload. The parked image uses
`smp=off` on four vCPUs and retains the existing IRQ/IPI progress contract.
The production image uses `limine_sdk_terminal.conf` and verifies the
production core, IPC and clock contracts. The production idle measurement
uses the host vCPU counters. [WaitSet idle fixture](../../userspace/system_apps/waitset_test/src/deadlines.rs),
[Parked IRQ checks](../../tools/irq_progress_markers.json),
[Production checks](../../tools/registry_production_markers.json)

## 7 December 2026 KVM results

Three fresh VM launches per topology used the same full terminal smoke
ISO, SeaBIOS, QEMU 11.1.4 q35/KVM, 512 MiB, standard VGA and 10 ns HPET
on a Ryzen 5 5500. The host filesystem cache stayed warm between launches.
The harness pinned guest vCPU `i` to host logical CPU `i`. CPUs 0–5 use
separate physical cores, and CPUs 6 and 7 share cores with CPUs 0 and 1.
Each median pools 15 timed trials across the three launches.
[Raw trial samples and provenance](op9-cpu-kvm-tcg-2026-12-07.json)

| vCPUs | Fixed median (ms) | Fixed min–max (ms) | Speedup | Efficiency | Independent jobs/s |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 235.49 | 234.32–236.96 | 1.00× | 100.0% | 34.0 |
| 2 | 122.99 | 119.22–126.99 | 1.91× | 95.7% | 65.6 |
| 4 | 64.57 | 63.16–66.85 | 3.65× | 91.2% | 120.1 |
| 8 | 43.11 | 41.62–43.48 | 5.46× | 68.3% | 184.7 |

The fixed workload meets the provisional 2- and 4-vCPU speedup targets.
Each measured fixed trial showed overlapping intervals on all requested
CPUs. The 1/2/4/8-vCPU fixed trials recorded 0/30/50/2 CPU changes at the
sample boundaries. The independent rate uses dispatch CPU count divided
by median group time for that scene.

| vCPUs | Launch to ready range (ms) | BSP scheduled runtime in 5 s idle (ms) | Guest PIT deliveries per sleep |
| ---: | ---: | ---: | ---: |
| 1 | 2,890–2,947 | 17.06–19.49 | 101 |
| 2 | 2,941–2,994 | 17.24–20.04 | 101–102 |
| 4 | 2,944–2,991 | 14.73–20.37 | 101 |
| 8 | 3,044–3,092 | 16.90–17.47 | 102 |

All secondary vCPU threads recorded zero scheduled runtime in the
five-second host windows. In the separate guest sleep windows the BSP
LAPIC stayed at zero. Two eight-vCPU runs each observed a single AP timer
delivery. All twelve timer waits delivered the expected elapsed event.

## TCG correctness and fallback

One TCG boot at each topology repeated the same checked work and CPU
coverage with the same ISO and host affinity. The fixed-work medians at
1/2/4/8 vCPUs were 1,474/739/357/298 ms. Terminal readiness ranged from
4.64 to 5.25 s. The BSP recorded 19.34–22.10 ms of scheduled runtime in
the five-second windows, and all secondary vCPU threads recorded zero.
The isolated guest waits recorded 102–103 PIT interrupts and zero LAPIC
timer interrupts.

The two `smp=off` KVM boots used the same kernel and initrd hashes as the
dispatch image. Four vCPUs came online and all worker samples came from the
BSP. The fixed median was 236.02 ms and the one-job rate was 33.8 jobs/s.
The guest delivered 101–102 PIT interrupts and zero LAPIC timer interrupts
in each idle wait. Both boots passed the IRQ fixture that wakes a halted AP
through the ready-queue publication path.

The two production KVM boots both reached the terminal in 2.39 s and
ran four dispatch CPUs. The fixed median was 64.38 ms. Idle BSP runtime
was 14.78–18.27 ms, with zero on the APs. A separate production boot with
`hpet=off` reported 10 ms PIT clock steps and passed the musl monotonic
clock and sleep checks with four dispatch CPUs.

The original OP4 matrix passed on 1/2/4/8 KVM vCPUs, including the
two-worker overlap and GPR/SIMD/TLS checks, futex, pthread lifecycle,
IPC descriptor passing and WaitSet. The original OP2 deadline workload
also passed with four dispatch CPUs. The QEMU harness and baseline
host tests and the generated ABI check passed.

## 9 December 2026 KVM results

Five fresh boots per topology used one full terminal smoke image on a
Ryzen 5 5600 with QEMU 11.1.4, q35/KVM, SeaBIOS, 512 MiB, x2APIC and
10 ns HPET. vCPU index matched host logical CPU index. The first six IDs
are distinct physical cores. IDs 6 and 7 share cores with 0 and 1.
The ISO SHA-256 is
`28e7b1b4fd1a957e2c9f12d6b6ea5a50d2aed68a1131ca98283953839e47236f`.
Each median below pools 25 trials after the per-boot warmup.
[Raw trials and provenance](../../build/performance/finish/cpu-kvm-final/results.json)

| vCPUs | Fixed median (ms) | Fixed min–max (ms) | Speedup | Efficiency | Independent jobs/s |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 227.13 | 222.71–237.33 | 1.00× | 100.0% | 35.9 |
| 2 | 118.37 | 114.62–123.68 | 1.92× | 95.9% | 68.2 |
| 4 | 62.68 | 61.29–69.57 | 3.62× | 90.6% | 125.4 |
| 8 | 42.37 | 39.99–43.02 | 5.36× | 67.0% | 189.3 |

Across the measured fixed trials, all requested CPUs overlapped in every
boot. CPU changes observed at slice boundaries totalled 0, 48, 126 and 0
at 1, 2, 4 and 8 vCPUs. The 2- and 4-vCPU speedups passed the 1.5× and
2.5× provisional targets. The 8-vCPU workload used two SMT sibling threads.

| vCPUs | Launch to ready range (ms) | BSP scheduled runtime in 5 s idle (ms) |
| ---: | ---: | ---: |
| 1 | 2,786–2,841 | 10.28–10.53 |
| 2 | 2,835–2,936 | 10.29–10.50 |
| 4 | 2,836–2,885 | 10.27–10.58 |
| 8 | 2,939–2,990 | 10.18–10.40 |

All AP vCPU threads recorded zero scheduled runtime in the host idle
windows. The guest timer waits recorded 101–102 PIT interrupts and zero
BSP LAPIC interrupts on all twenty boots. One eight-vCPU run registered a
single AP timer interrupt at the interval boundary. The pre-fix UP boot on
the same host returned its deadline event with 101 PIT and 101 BSP LAPIC
interrupts. The verifier rejected that baseline. The first post-fix UP
boot recorded 102 PIT and zero BSP LAPIC interrupts.
[Original idle failure](../../build/performance/finish/cpu-kvm.log),
[post-fix serial](../../build/performance/finish/cpu-kvm-final/1cpu-01/qemu-serial.full.log),
[timer policy](op2.md)

## 9 December 2026 TCG and production controls

The separate TCG series used a later full terminal smoke image containing
the installer smoke ordering change. One boot at each of 1, 2, 4 and 8 vCPUs
passed checked fixed work, independent jobs, CPU coverage, xAPIC round
trips and the guest idle budget. The corresponding fixed-work medians were
1,323.93, 698.35, 357.08 and 292.63 ms. These are TCG correctness timings.
[TCG series](../../build/performance/finish/reference-cpu-tcg/reference.json)

Two `smp=off` KVM boots exposed four online CPUs and one dispatch CPU.
The arithmetic ran on the BSP and the IRQ/ready-queue wake checks passed.
The fixed-work median was 233.40 ms. Two production KVM boots with
`hpet=off` used four dispatch CPUs, verified the same checksums and
passed the musl time fixture with 10 ms PIT ticks. Their 60 ms fixed-work
median is quantized by that clock. A third production boot reused the
same ISO with HPET and reported a 63.82 ms fixed-work median. It also
passed the core, IPC, time and retirement checks.
[Parked and PIT controls](../../build/performance/finish/reference-controls/reference.json),
[production HPET](../../build/performance/finish/production-hpet/results.json)

## Reproduction

```sh
out=build/performance/op9-cpu
taskset -c 0-7 python3 tools/smp_scaling_bench.py --output "$out/kvm" \
  --accel kvm --host-cpus 0 1 2 3 4 5 6 7 --boots 5
cp build/microkernel.iso "$out/dispatch.iso"
taskset -c 0-7 python3 tools/smp_scaling_bench.py --output "$out/tcg" \
  --iso "$out/dispatch.iso" --accel tcg --host-cpus 0 1 2 3 4 5 6 7
for mode in parked production; do
  taskset -c 0-7 python3 tools/smp_scaling_bench.py --output "$out/$mode" \
    --mode "$mode" --accel kvm --host-cpus 0 1 2 3 --boots 2
done
```

The harness retains each boot's markers, serial output and monotonic
samples. On a different host, substitute CPU IDs with the documented
physical-core and SMT placement for that host.

In `summary.json`, the original fixed-work median, range, and independent
job rate still pool measured trials for each topology. The additional
`between_boots` section gives each cold boot one observation: the median
fixed-work duration and dispatch CPUs divided by the median independent-job
duration, both excluding trial zero. It records the sample counts, ordered
per-boot values, median, range and median absolute deviation. One boot
does not estimate between-boot variation. These are diagnostics alongside
the existing KVM speedup gates, not new thresholds or TCG scaling claims.

### Optional live KVM witness

For a separately authorized Linux x86-64 KVM run with a frozen HPET image,
add `--require-kvm-witness` to `tools/smp_scaling_bench.py` and provide an
explicit `--iso`, `--accel kvm` and the existing host CPU placement. Use
a fresh output directory. The lower-level harness supports the same flag
with `--pin-vcpus`, `--performance-record` and an absolute canonical ISO
path. It does not accept topology or accelerator overrides in this mode;
the only allowed extra QEMU arguments are the pair `-nic none`.

The harness reads the live QEMU child it launched, after terminal readiness
and vCPU placement but before the measured idle interval and workload.
It records the child's identity, one matching `/dev/kvm` character-device
fd, one VM fd and an exact set of indexed vCPU fds in
`metadata.json` under `host.kvm_witness` (schema version 1). The vCPU
fd IDs must be `0` through `N-1` for the canonical `-smp N` launch.
KVM statistics fds are not vCPU fds. For the same child, QMP-provided
native thread IDs must belong to its task group, and each actual
affinity readback must equal its requested singleton. The leader's
affinity is recorded separately.

This is a point-in-time witness for the virtual accelerator configuration,
not a trace of `KVM_RUN`, a physical-core claim, or a timing qualification.
The ISO remains a caller-frozen input with the ordinary metadata SHA-256;
matching the exact launch arguments does not independently attest a CD-ROM
backing descriptor. A permission restriction, an unrecognized fd layout,
or a process race fails a required witness; there is no fallback to a global process search,
the declared accelerator, or launcher access to `/dev/kvm`. The usual
KVM and TCG runs without this flag keep their existing behavior.

The integrated `cpu-dispatch` reference replays each boot's full serial log and
metadata using the same marker and trial contracts as the live benchmark. It
recomputes the CPU summary and rejects differences from retained `results.json`
or `summary.json` before applying the unchanged KVM speedup targets. The replay
does not witness an accelerator or physical hardware independently, and cannot
requalify historical summaries without their original boot files.
