# Rounded vertical-gradient raster work

The SDK's optional card style uses a vertical background gradient. The shared
software renderer now interpolates a vertical gradient once per visible row.
Inside the rounded box and its border, the row can use the existing solid
span. Rounded edges and the inside border still use the same coverage and
source-over blend. Horizontal gradients keep per-pixel interpolation; group
masking, clipping, alpha and geometry-relative positioning are unchanged.

The release host benchmark paints the same clipped 640×360 scene with an
opaque vertical gradient, an alpha vertical gradient, and a horizontal
control. All three baseline and candidate first-frame pixel buffers are
byte-identical. An independent transposed-horizontal test also verifies
negative/fractional origins, clipped and one-row boxes, exact alpha, and
different corner and border geometries. The renderer host suite passed.

| Case | Baseline pooled median (ms) | Candidate pooled median (ms) | Faster paired medians |
| --- | ---: | ---: | ---: |
| Vertical, opaque | 4.085 | 0.309 | 7/7 |
| Vertical, alpha | 4.945 | 1.251 | 7/7 |
| Horizontal control | 3.865 | 3.963 | 2/7 |

The seven pairs alternate order on one pinned cloud logical CPU. Each value
is per paint. The horizontal time ranges overlap (3.634–9.904 ms before,
3.467–15.804 ms after); this noisy control does not establish a timing gain
or rule out a small regression. These host timings do not establish guest
frame-time or hardware performance. [Raw pairs and provenance](rounded-gradient-2026-12-22.json)

Reproduce with:

```sh
cargo run --locked --release --manifest-path runtime/dunit-render/Cargo.toml --example rounded_gradient_bench
```

Append `-- --pixels` for the one-draw-per-case little-endian ARGB stream,
rather than timing data. Compare unchanged fixture streams from both builds.
