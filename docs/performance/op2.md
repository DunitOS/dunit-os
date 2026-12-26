# OP2 clocks, deadlines and timer interrupts

## Clock and event policy

The kernel prefers the validated 64-bit HPET counter for monotonic time. HPET
provides a global counter independent of PIT interrupt delivery. In the QEMU q35
matrix its counter step is 10 ns. Without a usable HPET the clock advances by
10 ms per PIT IRQ0 or LAPIC watchdog tick. Masked or coalesced timer interrupts
can therefore make the coarse clock lag host wall time.
[Clock implementation](../../kernel/src/clock.rs)

The BSP keeps the 100 Hz PIT running, including while idle. IRQ0 advances the
fallback clock and schedules deferred timer work, which expires wait-queue
registrations and services devices. After the boot probe, the BSP LAPIC timer
runs as a one-shot watchdog. Each PIT IRQ0 postpones expiry by about 50 ms. If
boot saw no PIT delivery, the first watchdog interval is about 20 ms. On expiry
the watchdog supplies the BSP tick and rearms for about 10 ms until PIT IRQ0
resumes. APs arm their calibrated LAPIC preemption timers during task dispatch
and mask them before halting with no ready work. With HPET enabled, an AP
preemption interrupt from userspace also checks pending wait deadlines
after acknowledging the IRQ. The scheduler can wake a halted AP with an IPI.
[IRQ handling](../../kernel/src/interrupts.rs),
[AP dispatch](../../kernel/src/process/runner.rs),
[APIC calibration and delivery](../../kernel/src/arch/x86_64/mp.rs)

The wait queue stores absolute monotonic nanoseconds for WaitSet, poll,
sleep, IPC and futex timeouts. Both registration and expiry compare against
that deadline. PIT-only systems still observe 10 ms clock steps. IRQ delivery,
deferred expiry and runnable-to-user dispatch can delay a ready timer. The
overshoot here measures the requested deadline to the first userspace clock
read after WaitSet returns. OP5 measures the separate ready-to-HAL interval.
[WaitSet](../../kernel/src/syscall/wait_set.rs),
[Parking](../../kernel/src/process/parking.rs),
[Scheduler profile](scheduler-profile.md)

## Native verification

```sh
taskset -c 0-5 python3 tools/deadline_bench.py --apic-mode x2apic --cpus 4 \
  --output build/performance/op2-x2apic
taskset -c 0-5 python3 tools/deadline_bench.py --apic-mode xapic --cpus 4 \
  --iso build/microkernel.iso --output build/performance/op2-xapic
taskset -c 0-5 python3 tools/deadline_bench.py --apic-mode x2apic --cpus 4 \
  --pit-masked --output build/performance/op2-watchdog
```

The driver tests SeaBIOS and OVMF and defaults to 1 and 4 vCPUs. The Limine MP
request enables x2APIC if supported. The xAPIC run hides the x2APIC CPU feature
in QEMU. Both normal modes test HPET and PIT-only configurations. The masked
run uses HPET and builds a separate terminal smoke ISO with `bsp_pit_irq=off`.
The driver verifies observed APIC mode, firmware, clock, vCPU and dispatch
counts, AP timer and IPI activity at boot, and a remote CPL3 IPI stop on SMP.
Each run checks HPET progress with interrupts masked or confirms PIT fallback,
and checks cross-CPU brackets for the selected clock.
[Limine request](../../kernel/src/arch/x86_64/limine.rs)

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
reads are sequential, so IRQ deltas can include a boundary event. With normal
PIT routing the driver requires PIT IRQs and zero BSP LAPIC IRQs. With IRQ0
masked it requires zero PIT IRQs and BSP LAPIC progress. Each AP can deliver
at most one timer IRQ across the idle window and must deliver timer IRQs under
load.
[Guest fixture](../../userspace/system_apps/waitset_test/src/deadlines.rs),
[Matrix driver](../../tools/deadline_bench.py)

## 7 December 2026 KVM results

The reference run used QEMU 11.1.4 with q35, 512 MiB, standard VGA and CPU
passthrough on a Ryzen 5 5500. The runner and VM shared the affinity of six
distinct physical cores, CPUs 0–5. All eight cases used a single full
terminal smoke ISO. Every boot reported xAPIC MMIO. The guest used 10 ns
HPET counter steps or 10 ms PIT steps as requested.
[Raw trials and provenance](op2-kvm-2026-12-07.json)

Recheck the retained xAPIC reference without QEMU:

```sh
python3 tools/check_deadline_archive.py docs/performance/op2-kvm-2026-12-07.json
```

This verifies all eight saved firmware/clock/CPU lanes and 1,544 wake observations
using the current trial checks. It recomputes nearest-rank p95 and maxima for
each scene without warmups. It does not attest the original launch artifacts,
validate the later x2APIC or masked-IRQ0 series, or replace a new native run.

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

## 9 December 2026 KVM results

All ten runs used QEMU 11.1.4, q35, 512 MiB, standard VGA and four dispatch
vCPUs on an AMD Ryzen 5 5600. The runner and VM shared affinity to six physical
cores, CPUs 0–5. The images were working-tree builds based on `0890309d1e0a`.
Eight normal runs shared `terminal-pre-crc.iso`. The two masked runs shared
`terminal-pit-masked.iso`, which had a different kernel build. The recorded
SHA-256 digests identify the two test images.

```text
13c1c67f8ae09d58df1a932921d60f967a48d080f26c0e76e7b7ded467b93335  terminal-pre-crc.iso
2d8a6cee24850909368c982d37ec3d9e66ac0d7dfaf88485dfbff77b94fa7d38  terminal-pit-masked.iso
```

All 1,930 wakes returned the expected event, including warmups and idle waits.
Each p95 is the nearest-rank value across 80 measured wakes for its scene.
All three APs reported zero idle LAPIC IRQs in every case.

| Firmware | APIC | Clock | IRQ0 | Quiet p95 / max (ms) | Loaded p95 / max (ms) | Idle PIT IRQs | Idle BSP LAPIC IRQs |
| --- | --- | --- | --- | ---: | ---: | ---: | ---: |
| BIOS | xAPIC | HPET | On | 6.99 / 7.27 | 6.99 / 7.02 | 101 | 0 |
| BIOS | xAPIC | PIT | On | 7.00 / 7.00 | 7.00 / 7.00 | 101 | 0 |
| UEFI | xAPIC | HPET | On | 7.00 / 7.01 | 6.99 / 7.02 | 102 | 0 |
| UEFI | xAPIC | PIT | On | 7.00 / 7.00 | 7.00 / 7.00 | 101 | 0 |
| BIOS | x2APIC | HPET | On | 7.00 / 7.01 | 6.99 / 7.00 | 101 | 0 |
| BIOS | x2APIC | PIT | On | 7.00 / 7.00 | 7.00 / 7.00 | 101 | 0 |
| UEFI | x2APIC | HPET | On | 7.00 / 7.17 | 6.99 / 7.00 | 102 | 0 |
| UEFI | x2APIC | PIT | On | 7.00 / 7.00 | 7.00 / 7.00 | 101 | 0 |
| BIOS | x2APIC | HPET | Masked | 17.05 / 17.09 | 11.02 / 11.03 | 0 | 102 |
| UEFI | x2APIC | HPET | Masked | 11.05 / 13.03 | 13.01 / 13.04 | 0 | 102 |

The masked idle windows lasted 1,017 ms on BIOS and 1,014 ms on UEFI. During
the five loaded trials, the BSP delivered 220 LAPIC IRQs on BIOS and 240 on
UEFI. Each AP delivered 220–241 LAPIC IRQs across those trials. The normal
runs delivered 200 PIT IRQs and zero BSP LAPIC IRQs during the loaded trials,
with 200–201 LAPIC IRQs on each AP. The runner wrote raw trials and launch
metadata to `build/performance/finish/op2-xapic/results.json`,
`build/performance/finish/op2-x2apic/results.json` and
`build/performance/finish/op2-watchdog/results.json`.

Boot calibration needs either a usable HPET or incoming PIT IRQ0. If both
are unavailable, calibration times out before the BSP LAPIC watchdog can be
armed, as it did with the original periodic fallback. The physical CPU and
firmware checks remain on the bare-metal roadmap.
[APIC calibration](../../kernel/src/arch/x86_64/mp.rs),
[Bare-metal roadmap](../../DUNIT_OS_BARE_METAL_ROADMAP.md)

### Absolute deadline checks

The follow-up ran the same ten configurations after the wait queue moved
to nanosecond deadlines and active APs began checking them. All 1,930
waits returned their expected events, including warmups and idle. Normal
boots shared one terminal smoke ISO and measured 101 PIT IRQs and zero
BSP LAPIC timer IRQs in each idle window. Both IRQ0-masked boots measured
101 BSP LAPIC timer IRQs and zero PIT IRQs. Idle AP timer counts were zero
in all ten cases and every AP made timer progress under load.

Across these boots the p95 overshoot ranged from 7.000 to 7.098 ms in
the quiet scene and 6.994 to 7.015 ms in the loaded scene. Maximum observed
overshoot was 7.431 ms in the quiet BIOS watchdog case. The results retain
the ISO digests and per-trial counter and delay records.
[xAPIC](../../build/performance/roadmap-next/deadlines-xapic/results.json),
[x2APIC](../../build/performance/roadmap-next/deadlines-x2apic/results.json),
[IRQ0-masked x2APIC](../../build/performance/roadmap-next/deadlines-watchdog/results.json)
