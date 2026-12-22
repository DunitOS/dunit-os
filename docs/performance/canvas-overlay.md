# Software SDK canvas overlay

The SDK paints a premultiplied component layer over each damaged canvas region.
The painter walks clipped source and destination row spans and blends two
channels at a time in independent 16-bit lanes. For each channel product
`p <= 255²`, `(p + 1 + (p >> 8)) >> 8` is exactly `floor(p / 255)`.
The biased products and the later channel sums cannot carry across lanes.
The mask still saturates out-of-range RGB; alpha zero leaves the destination
untouched and alpha 255 replaces it. The public dimensions, clip and source
snapshot are unchanged. This path does not require SIMD or a newer CPU target.

The release host comparison used identical benchmark input and fixed work
on one pinned cloud logical CPU. Each pair alternates execution order, with
one warmup and five measured samples per scene. Complete before/after outputs
match byte for byte, including clipped-out pixels and padded destination rows.
The scalar regression covers every source alpha, every destination channel
value and source channels that need saturation.

| Scene | Pooled median before → after (ms/paint) | Lower candidate paired medians |
| --- | ---: | ---: |
| 1280×720 opaque | 0.696 → 0.557 | 7/7 |
| 1280×720 mostly transparent | 1.045 → 0.936 | 6/7 |
| 1280×720 mixed alpha | 5.034 → 3.809 | 7/7 |
| 349×77 mixed-alpha clip, padded destination | 0.1453 → 0.1124 | 7/7 |

The mixed full-frame trials ranged from 4.814–5.823 ms before and 3.615–4.375 ms
after. Other ranges overlap and the raw data retains scheduling outliers.
These are host raster timings, not application frame cadence or KVM/physical
performance and do not close an OP9 budget.

Run `cargo run --locked --release --manifest-path runtime/dunit-render/Cargo.toml --example canvas_overlay_bench`.
Add `-- --pixels` for the four complete output buffers as little-endian ARGB.
[Raw paired trials and provenance](canvas-overlay-2026-12-22.json)
