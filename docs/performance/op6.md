# OP6 input and IPC latency

## KVM baseline

`python3 tools/performance_baseline.py --pipeline --accel kvm --cpus 4 --output build/op6/profile-base-4`
builds the full smoke image and runs the latency fixture through `qemu_test.py`.
Repeat with `--reuse-image --cpus 1 --output build/op6/profile-base-1` to use the
same ISO. Both runs used QEMU 11.1.2, q35 with KVM and host CPU, 512 MiB and
1920×1080 software scanout. Kernel dispatch matched the requested vCPU count.
The ISO SHA-256 was
`80d14bcbe35c8cdd87ae6165a2cd41701a9a5ce75a9746d3b94c09e538c18357`.

The smoke kernel timestamps keyboard and pointer entries and IPC messages
until delivery. A coalesced pointer entry retains the oldest timestamp.
The scheduler uses the same HPET clock for ready-to-run delay. The histogram
values below are half-open bucket ranges, in milliseconds.

| vCPUs | Keyboard p95 / p99 | Pointer p95 / p99 | IPC p95 / p99 | Ready→run p95 / p99 |
| --- | --- | --- | --- | --- |
| 1 | 16.384–32.768 / 16.384–32.768 | 16.384–32.768 / 16.384–32.768 | 0.512–1.024 / 1.024–2.048 | 0.256–0.512 / 1.024–2.048 |
| 4 | 16.384–32.768 / 16.384–32.768 | 16.384–32.768 / 16.384–32.768 | 0.256–0.512 / 1.024–2.048 | 0.032–0.064 / 0.032–0.064 |

Kernel keyboard, pointer and per-inbox IPC high-water marks were 10/24/24
on 1 vCPU and 12/24/24 on 4 vCPUs, with zero overflows in the measured window.
The SDK verifies all 24 wheel detents and the final scroll position in both
the paced stream and the single-packet burst. It verifies the complete short-
and long-field text, the drag selection and normal client exit. SDK stage timings
and compositor frame intervals are recorded alongside the queue histograms.

| vCPUs | 24 short characters p95 (ms) | 24 long-field characters p95 (ms) | Peak SDK input depth |
| --- | ---: | ---: | ---: |
| 1 | 731.83 | 750.52 | 39 |
| 4 | 750.96 | 750.30 | 39 |

Each stream has five measured trials after warmup, so p95 and p99 are both
the largest observation. Across the typing trials the median proportion of
client redraw time spent awaiting FrameDone was 94–97%. Queue residence,
scheduler, client and compositor counters are independent aggregates.
The host stream timer includes QMP injection and serial polling. Physical
scanout, exclusive CPU time and cross-stage per-event correlation are unmeasured.
