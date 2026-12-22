# OP7 software rendering

## Renderer layout preparation

The component renderer applies resolved layout attributes and text suffixes to
the existing arena. The node IDs, topology and name index are retained. The
previous renderer created a second tree and copied each node into it before
layout. Layout and style validation still run for each eligible frame.

The host input benchmark runs 24 updates at 640×360, one warmup and five
measured trials per scene. Pixel checksums and damaged pixel counts matched
before and after. The same allocator counters were enabled in both builds.

| Scene | Render allocations before → after | Median render time before → after (ms) |
| --- | ---: | ---: |
| Wheel | 13,405 → 13,117 | 4.012 → 4.046 |
| Short field | 3,886 → 3,574 | 2.428 → 2.419 |
| Long field | 4,391 → 4,079 | 6.176 → 6.176 |
| Selection | 4,224 → 3,912 | 5.948 → 5.993 |

The result is a repeatable allocation reduction. The timing ranges overlap.
Reproduce with `cargo run --locked --release --manifest-path runtime/dunit-component/Cargo.toml --example input_render_bench`.

## Raster and damage profile

Host release measurements use the Ryzen 5 5500, Rust nightly 1.102.0
(`6181cc4f0`) and one warmup plus five trials. Each line below reports the
median per operation. The benchmark calls the same damage planner, glyph
cache, SVG renderer, blend and blur routines used by the desktop or SDK.

| Work | Median |
| --- | ---: |
| Plan twelve non-overlapped 64×32 updates | 0.147 µs |
| Reject a partially covered update | 0.008 µs |
| Rasterize the fixed glyph sequence | 78.2 µs |
| Fetch the same warm glyph sequence | 0.205 µs |
| Decode and rasterize the 64×64 Files SVG | 161.7 µs |
| Scalar 1920×1080 ARGB blend | 5.540 ms |
| SSE2 1920×1080 ARGB span blend | 1.292 ms |
| Copy one packed 1920×1080 frame | 0.372 ms |
| 1920×1080 horizontal and vertical blur, radius 12 | 8.221 ms |

The copy corresponds to roughly 22 GB/s of payload on this host. These buffers
fit in the host cache, so the result describes this copy workload. The glyph
profile retains 16 cache entries with 2,415 bytes of coverage. The input
benchmark above includes layout, diff and paint and the layout comparison
isolates the removed allocations by keeping the same input and damage.

`cargo run --locked --release --manifest-path runtime/dunit-component/Cargo.toml --example raster_bench`
replays these host timings. [Raw host trials](op7-host-2026-12-01.json)

The exact-pixel test covers all source alpha values,
unaligned rows, tails, both alpha endpoints and translucent destinations. The
native 4-vCPU KVM fixture reached the compositor's ARGB span path. The backdrop
fixture and the effects fixture each matched four framebuffer goldens. In the
component fixture both partial commits composed, copied and presented exactly
15,360 pixels on a 2,073,600-pixel display. The native userspace target includes
SSE2 and the HAL preserves its
state through FXSAVE/FXRSTOR. AVX remains gated on XSAVE state management.

## Vertical box filter

The shared vertical filter emits and updates each interior column sum in one
tile loop, using one reciprocal for the fixed-width window. Clipped edges,
integer rounding, the large-divisor fallback and opacity are unchanged. The
render test suite checks the result against a naive filter at the tile
boundary, at overlapping edges and with a window larger than 4096 samples.

On one pinned cloud logical CPU, the existing release raster benchmark
measured a 1920×1080 radius-12 horizontal+vertical pass. The candidate median
was lower in all seven alternating-order pairs. The pooled median was
14.328 → 12.046 ms per operation (−15.9%); the ranges were 10.629–20.077 ms and
9.317–61.542 ms, respectively. Raw trials retain the long outlier: concurrent
cloud activity makes this a host microbenchmark, not a desktop frame-time,
KVM or hardware result. [Paired trials and provenance](blur-vertical-2026-12-22.json)

## Fixed game and native raster workers

The SDK fixture advances sixteen bouncing spheres and traces a 1024×576
orthographic scene with depth testing and shading. Each frame uses one
immutable scene snapshot. The serial path and the main thread plus one
persistent SDK worker use identical raster code. A single condition-variable
slot hands off the lower rows. Both paths reuse their private pixel buffers.
Small regions use the serial path. Per-pixel depth order stays local to each
ray, so these bands require no cross-band samples. The UI thread owns the
window and publishes a frame after both bands are complete.

Reproduce with `python3 tools/test_sdk_gui_fixture.py raster --accel kvm --cpus 4 --run-dir build/op7/raster-4`.
Use `--reuse-image --cpus 1 --run-dir build/op7/raster-1` for the paired UP run.
The same DWM ISO booted in q35/KVM with 512 MiB and a 1920×1080 software
compositor. All five measured trials in each mode completed sixteen frames
after warmup, with the same pixel checksum `3693560208944190779` from all
sixteen frames. The fixture also checks byte-for-byte parity before timing,
the small-region path, the successful FrameDone count and worker join.

| vCPUs | Raster lanes | Simulation (ms) | Raster (ms) | Publication (ms) | FrameDone within publication (ms) |
| --- | ---: | ---: | ---: | ---: | ---: |
| 1 | 1 | 0.117 | 208.728 | 89.146 | 12.235 |
| 1 | 2 | 0.117 | 209.485 | 97.050 | 14.728 |
| 4 | 1 | 0.157 | 210.404 | 88.155 | 75.180 |
| 4 | 2 | 0.145 | 108.999 | 195.258 | 182.890 |

These are medians for sixteen frames. Raster includes worker synchronization.
Publication includes buffer copy, IPC and FrameDone. Separate compositor
intervals record compose and present time. The 4-vCPU two-lane raster stage
was 1.93× faster. Total simulation, raster and publication stayed near 300 ms
because the compositor's frame cadence bounded this scene. The UP run showed
no benefit from worker coordination.

## Release profile and image budget

The native DWM fixture was built with default Cargo release settings and with
`opt-level = "z"`, `lto = "fat"`, `codegen-units = 1`. Set
`run.fixture_release_profile` to `"size"` in a copy of the fixture markers and
pass it using `--markers-file` to reproduce the second profile. Both profiles
used the same kernel, compositor and fixed native input. The change applied
to the fixture ELF and its linked libraries.

| Profile | Fixture ELF (bytes) | ISO (bytes) | Free space on 128 MiB installer ESP (bytes) | 4-vCPU raster median, one / two lanes (ms) |
| --- | ---: | ---: | ---: | ---: |
| Release | 239,032 | 261,767,168 | 7,990,784 | 210.404 / 108.999 |
| Size, fat LTO, one codegen unit | 186,976 | 261,715,968 | 8,042,496 | 222.200 / 114.231 |

The size build reduced the fixture ELF by 21.8%. Its repeated build reproduced
the ELF and initrd byte for byte. The two complete ISO hashes differ. In each
build the installer ESP's initrd matched the Live initrd exactly and fit the
configured image budget. The default release profile gives faster fixed raster
work in these trials. [Native trials and image hashes](op7-kvm-2026-12-01.json)
