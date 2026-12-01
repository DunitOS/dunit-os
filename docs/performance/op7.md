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
