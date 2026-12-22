# Software rounded group masks

The group painter snapshots only corner pixels with coverage below 255 before
drawing descendants. On a given rounded corner row, moving toward the arc
center cannot reduce coverage. The updated painter scans inward separately
from each visible edge and stops that side at the first fully covered pixel.
The snapshot still records every pixel that can change after the group paints.
Equal-opacity input and output also cancel the shared alpha factor, allowing
the existing RGB interpolation; different-opacity pixels still use weighted
premultiplied arithmetic. Fully transparent pixels preserve the existing rules.

Host tests compare the new scan to per-pixel coverage across clipped and
offscreen groups on padded destination rows, and alpha blending to the weighted
scalar reference. Four complete before/after ARGB buffers are identical.

The release benchmark drew fixed 793×674 groups, clipped against a 1024×768
destination with seven extra pixels per row. Each variant used the same
source, buffers and reset outside each timed interval and ran on logical
CPU 7 in the shared Linux cloud host. The five timed samples from each of
seven alternating-order pairs are in [the raw trials](rounded-group-mask-2026-12-22.json).

| Mask | Pooled median before → after (ms/paint) | Lower candidate paired medians |
| --- | ---: | ---: |
| 216 px radius, opaque | 0.720 → 0.399 | 7/7 |
| 216 px radius, equal translucent alpha | 0.718 → 0.383 | 7/7 |
| 216 px radius, different alphas | 0.701 → 0.380 | 7/7 |
| 12 px radius, opaque control | 0.0525 → 0.0570 | 4/7 |

The small-mask ranges overlap and show no reproducible improvement. The
large-mask comparisons describe the host painter only, not desktop frame
latency, virtual-machine timing or physical-hardware performance.

A separate stock SDK backdrop fixture boot in QEMU TCG matched all four
reviewed 480×240 client framebuffer crops (dark, changed, light and restored).
It also passed independent partial damage/restore and exited cleanly. The
backdrop gate checks visual correctness, not a guest timing gain.

Run `cargo run --locked --release --manifest-path runtime/dunit-render/Cargo.toml --example rounded_group_mask_bench`.
Add `-- --pixels` for the four complete output buffers as little-endian ARGB.
