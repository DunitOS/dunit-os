# OP2 clocks, deadlines and timer interrupts

## Clock and event policy

The kernel prefers the validated 64-bit HPET counter for monotonic time. HPET
provides a global counter independent of PIT interrupt delivery. In the QEMU q35
matrix its counter step is 10 ns. Without a usable HPET the clock advances by
10 ms for each delivered IRQ0. Masked or coalesced IRQ0s can therefore make
PIT-only guest time lag host wall time. [Clock implementation](../../kernel/src/clock.rs)

The BSP keeps the 100 Hz PIT running, including while idle. IRQ0 advances the
fallback clock and schedules deferred timer work, which expires wait-queue
registrations and services devices. The BSP LAPIC timer is used for the boot
probe and then masked. APs calibrate their LAPIC preemption timer against the
boot tick cadence, arm it during task dispatch, and mask it before halting with
no ready work. The scheduler can wake a halted AP with an IPI.
[IRQ handling](../../kernel/src/interrupts.rs),
[AP dispatch](../../kernel/src/process/runner.rs),
[APIC calibration and delivery](../../hal/src/mp.c)

An absolute WaitSet timer is ready once the monotonic clock reaches its
deadline. If it must block, the wait queue rounds the deadline up to a 10 ms
scheduling tick. IRQ delivery, deferred expiry and runnable-to-user dispatch
can all add delay beyond that rounding. The overshoot here measures the
requested deadline to the first userspace clock read after WaitSet returns.
It covers a different interval from the OP5 ready-to-HAL latency measurement.
[WaitSet](../../kernel/src/syscall/wait_set.rs),
[Parking](../../kernel/src/process/parking.rs),
[Scheduler profile](scheduler-profile.md)

## Native verification

```sh
taskset -c 0-5 python3 tools/deadline_bench.py --output build/performance/op2-timers
```

The driver builds one full terminal smoke ISO and tests SeaBIOS and OVMF,
HPET and PIT-only, and 1 and 4 vCPUs. Reuse that image with
`--iso build/microkernel.iso`. The driver validates observed firmware, clock,
vCPU and dispatch counts, AP timer and IPI activity at boot, and a remote CPL3
IPI stop on SMP. Each run checks HPET progress with interrupts masked or
confirms PIT fallback, and checks cross-CPU brackets for the selected clock.

The guest first waits on a single 1,003 ms absolute timer to sample idle IRQs.
Then it runs quiet and loaded scenes, each with a warmup and five measured
trials of 16 waits. The waits repeat 13, 17, 23 and 29 ms intervals. Four
continuously runnable arithmetic workers provide load and each must make
progress during every loaded trial and join cleanly afterward. Each timer must
return its exact token and elapsed event, with no early return and less than
500 ms of overshoot. The 500 ms limit detects missed wakes in this test.

The smoke kernel exposes the existing PIT and per-CPU LAPIC delivery counters
through a private DebugLog selector. The fixture reads the counters close to
each timing boundary and reports results after the workers join. Counter
reads are sequential, so IRQ deltas can include a boundary event. The driver
checks that the BSP LAPIC stays masked, APs have at most one timer event each
across the idle window, and every active AP delivers timer events under load.
[Guest fixture](../../userspace/system_apps/waitset_test/src/deadlines.rs),
[Matrix driver](../../tools/deadline_bench.py)

## 7 December 2026 KVM results

The reference run used QEMU 11.1.4 with q35, 512 MiB, standard VGA and CPU
passthrough on a Ryzen 5 5500. The runner and VM shared the affinity of six
distinct physical cores, CPUs 0–5. All eight cases used a single full
terminal smoke ISO. Every boot reported xAPIC MMIO. The guest used 10 ns
HPET counter steps or 10 ms PIT steps as requested.
[Raw trials and provenance](op2-kvm-2026-12-07.json)

Each quiet and loaded p95 is the nearest-rank value across 80 measured
wakes from one boot. All 1,544 wakes, including warmups and idle waits,
returned the expected event. There were zero early or missed wakes.

| Firmware | Clock | vCPUs | Quiet p95 / max (ms) | Loaded p95 / max (ms) | Idle PIT IRQs | Idle AP LAPIC IRQs |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| BIOS | HPET | 1 | 7.26 / 7.32 | 16.99 / 17.24 | 102 | — |
| BIOS | HPET | 4 | 7.19 / 7.25 | 6.99 / 7.01 | 101 | 0, 0, 0 |
| BIOS | PIT | 1 | 7.00 / 7.00 | 17.00 / 17.00 | 101 | — |
| BIOS | PIT | 4 | 7.00 / 7.00 | 7.00 / 7.00 | 101 | 0, 0, 0 |
| UEFI | HPET | 1 | 7.25 / 7.31 | 16.99 / 16.99 | 101 | — |
| UEFI | HPET | 4 | 7.23 / 7.42 | 6.99 / 7.00 | 102 | 1, 0, 0 |
| UEFI | PIT | 1 | 7.00 / 7.00 | 17.00 / 17.00 | 101 | — |
| UEFI | PIT | 4 | 7.00 / 7.00 | 7.00 / 7.00 | 101 | 0, 0, 0 |

The idle windows lasted 1,008–1,012 ms. With four vCPUs, each AP delivered
200 LAPIC timer IRQs over the five loaded trials, while the BSP delivered
200 PIT IRQs and zero LAPIC timer IRQs. With one vCPU, the BSP delivered
220 PIT IRQs across the same loaded trials, which took about 200 ms longer
in total. PIT-only overshoot is quantized by the guest clock. The series
has one cold boot per configuration and supplies no latency guarantee.

The existing WaitSet suite passed on BIOS with HPET and UEFI with PIT.
The scheduler suite passed both profiled and unprofiled runs on BIOS with
HPET. The separate `smp=off` image ran the IRQ progress suite with four
online CPUs and one dispatch CPU for both firmware and clock combinations.
It confirmed that a ready-queue publication woke a halted AP and that PIT
and IPI delivery continued through interruptible syscall work. The host
clock and IRQ mailbox tests, ABI conformance and production kernel compile
check passed. [WaitSet suite](../../tools/waitset_markers.json),
[Scheduler suite](../../tools/scheduler_profile_markers.json),
[IRQ progress suite](../../tools/irq_progress_markers.json)

OP2 still requires x2APIC qualification and physical machine and firmware
evidence. The current Limine MP request leaves its flags at zero, and the
observed boots exercised xAPIC. [Limine request](../../hal/src/limine.c),
[Bare-metal roadmap](../../DUNIT_OS_BARE_METAL_ROADMAP.md)
