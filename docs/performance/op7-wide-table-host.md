# Wide table column geometry

Header and row painting now use a single left-to-right column prefix per
painted header or row. Widths, including unused trailing widths, are still
validated before drawing any column. A fully clipped header does not visit
columns. The iterator allocates nothing, preserves scalar f32 addition order,
and leaves hit testing and the table model unchanged.

Four Linux host tests passed: scalar bit parity at 3/32/128 columns, invalid
and overflowing geometry, full strided ARGB parity against scalar geometry,
and suppression of header work under body-only damage.

## Fixed host scenes

The same 640×360 scene and DejaVu Sans font were used in both release builds.
The 3-, 32-, and 128-column cases use the full scene damage clip; a separate
128-column case excludes the header from that clip. Both representative
four-frame little-endian ARGB streams were byte-identical (3,686,400 bytes).
Separate hash probes after every warm-up and measured pair matched the
representative stream and each of its four lane hashes.

| Scene | Median baseline → candidate (ms/24 paints) | Paired candidate/baseline median (IQR) | Faster pairs |
| --- | ---: | ---: | ---: |
| 3 columns, full | 10.554 → 10.501 | 0.98048 (0.97243–1.00552) | 6/8 |
| 32 columns, full | 67.022 → 67.631 | 0.99995 (0.98621–1.01902) | 4/8 |
| 128 columns, full | 78.579 → 66.284 | 0.84259 (0.83290–0.85581) | 8/8 |
| 128 columns, body only | 67.938 → 56.125 | 0.83988 (0.80276–0.85016) | 8/8 |

The paired median reduction was **15.74%** for the full 128-column scene and
**16.01%** for its body-only counterpart. Both passed the preset minimum 5%
reduction and 7/8 faster-pair criterion. The 3-column control did not cross
the preset +3% paired median regression threshold; its timing range crosses
parity and does not establish a gain. The 32-column result is inconclusive.

## Reproduce

Use the original renderer source from
`88f1fcc0f7bcd0bcb8394a68e833b8a85aad4716`
(`table.rs` Git blob `ab8308855ee33ee2dcb303af93738a87e12221e6`)
as the baseline and this renderer as the candidate. Give the baseline an
exact copy of `examples/wide_table_bench.rs` from the candidate
(Git blob `2d870c1aaef84ce159b96c04078eb39701cc3c3a`). Both builds
use the same Cargo.lock, cached dependency and DejaVu Sans bytes. Build with
the original release/LTO profile, fresh separate target directories, and the
same pinned x86_64 Linux nightly rustc `bd0fb336e` and Cargo `27b02cce6`:

```sh
CARGO_TARGET_DIR="$target" CARGO_BUILD_JOBS=1 CARGO_INCREMENTAL=0 \
CARGO_PROFILE_RELEASE_DEBUG=0 taskset -c 4 cargo build --locked --offline \
  --release --example wide_table_bench --manifest-path runtime/dunit-render/Cargo.toml
taskset -c 4 "$target/release/examples/wide_table_bench" --pixels > "$target/scene.argb"
```

Compare the two complete `scene.argb` files before timing. Run the same
binaries without `--pixels` using two unscored warm-up pairs (AB then BA)
and eight measured pairs alternating AB/BA. Each binary warms each lane and
emits five time samples of 24 paints. Take the median per process per lane,
then compute the candidate/baseline ratio within each pair. The table reports
the median and inclusive quartiles of those ratios; the percentage reduction
is one minus the paired median, not a division of the illustrative ms medians.
Run separate raster hash probes after each pair, outside the timed interval.

The guarded cloud run used one logical CPU (CPU 4), one build job, and no
network or incremental builds. Both builds, the parity checks and timings
completed in 42.582 s. Minimum available RAM was 3,889,238,016 B and peak
sampled temporary-space use was 23,531,520 B; the 3 GiB RAM and 512 MiB
temporary-space floors and 120 MiB growth cap were not crossed.

Evidence SHA-256:

| Artifact | SHA-256 |
| --- | --- |
| Representative four-frame ARGB stream (both builds) | `8a7ccc7cce2b87d5bcfa2c7067e3a01abcc2e2650c4edfb6838a4eff9047cf37` |
| Aggregated benchmark summary | `1207f0630abaa78fa773fa97f34a956ddf55012187d3b5801a48486968a92df5` |
| Recorded timing pairs and repeated raster hashes | `ae1d77334db32c024ad45e4bf7217f174b3f3f0349b482859a14a2857959ffcb` |
| Resource guard samples | `4719ab5fe496becc4b47709e89559d951e2fbd808aa986e5fabc005fe148f0d6` |
| Retained benchmark evidence archive | `f8c4c76f50b1f640185718ed69b3fddd9b47b4dadb1f1d39e3877425d5160e5e` |
| Retained host unit-test evidence archive | `63b1ac63303fb9a315c88c24590a415b0db404bf49fb313c1876580e45aa2b3b` |

These are fixed-scene host software-renderer results, not native guest,
compositor, GPU, physical-device, or OP9 results. Native scrolled wide-table
validation was not run.
