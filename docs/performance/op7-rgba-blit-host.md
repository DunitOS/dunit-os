# Straight-alpha RGBA sprite spans

Intersect the sprite with the active surface clip before touching pixels.
Walk only visible spans of complete source pixels, including a partial final
row, and keep the existing straight-alpha src-over blend and destination
stride. No premultiplied-layer, compositor, or ABI changes.

Linux host qualification on the actual queued #35 renderer passed the three
RGBA unit tests, all ten existing surface integration tests, and the separate
short-backing integration test, using pinned nightly and locked offline Cargo.
The former scalar traversal is the oracle for full-buffer parity with mixed
alpha, negative offsets, truncated source rows and nested clips. A separate
wide-integer witness covers origins and dimensions that could overflow that
former traversal. The short-backing fixture checks the present pixel prefix
and the untouched stride pad.

## Fixed host scenes

Both builds use the same three shipped Breeze 32px raw MIME icons in a 4×4
grid, with Files spacing on a 430×334 buffer and a 441-pixel destination
stride. The second case composites the same grid through nested clips with a
5-pixel-high damage rectangle. Compare complete little-endian ARGB streams,
including stride pads: the old and new representatives were byte-identical
(1,178,352 bytes each), and all 20 repeated stream probes matched the full
and per-lane hashes. The representative full and nested-damage lanes changed
11,164 and 447 pixels respectively; neither is a blank-render control.

| Scene | Median baseline → candidate (ms/96 paints) | Paired candidate/baseline median (IQR) | Faster pairs |
| --- | ---: | ---: | ---: |
| Full 16-icon grid | 2.307 → 1.561 | 0.67510 (0.67290–0.68556) | 8/8 |
| Nested 5px damage | 1.502 → 0.055 | 0.03648 (0.03569–0.03723) | 8/8 |

The paired median time fell **32.49%** for the full grid and **96.35%** for
the narrow nested-damage scene. The full-grid control did not cross the
preset +3% regression veto. The damage scene passed the minimum 5%
reduction and 7/8 faster-pair criterion, with both order medians below 1.

## Reproduce

Use the original renderer from
`644301a279e130b319fb7843bfea67b4600b33bb` (original `surface.rs` Git
blob `c06e0d69b9fd1f7f7fb5afa55d147add806c5f16`) as the baseline and this
renderer as the candidate. Give the baseline an exact copy of
`examples/rgba_sprite_bench.rs` from the candidate (Git blob
`fed1c3b3c4f55bb93727bbd5b29b820f367ac78d`). Both builds used the same
Cargo lock, cached dependency and shipped icon bytes. The only
difference among the 105 measured input files was `surface.rs`. Keep the
original release/LTO profile, fresh separate target directories, and the
same pinned x86_64 Linux nightly rustc `bd0fb336e` and Cargo `27b02cce6`:

```sh
CARGO_TARGET_DIR="$target" CARGO_BUILD_JOBS=1 CARGO_INCREMENTAL=0 \
CARGO_PROFILE_RELEASE_DEBUG=0 taskset -c 4 cargo build --locked --offline \
  --release --example rgba_sprite_bench --manifest-path runtime/dunit-render/Cargo.toml
taskset -c 4 "$target/release/examples/rgba_sprite_bench" --pixels > "$target/scene.argb"
```

Compare complete frame streams before timing. Run the same binaries without
`--pixels`: two unscored warm-up pairs (AB then BA) and eight scored pairs
alternating AB/BA. Each process warms both lanes and emits five timing samples
per lane, with 96 paints per sample. First take each process/lane median, then
the B/A ratio within the pair. The table gives the median and inclusive
quartiles of eight ratios; percentage reduction is one minus the paired
median, not a division of the illustrative ms medians. Perform a separate
stream length and hash check for each binary after every pair, outside the
timed interval.

The guarded Linux host run used CPU 4, one build job, and no network or
incremental builds. Both builds, parity checks and timings completed in
13.448 s. Minimum available RAM was 4,956,221,440 B and peak sampled
temporary-space growth was 16,760,832 B. Entry floors were 3.5 GiB RAM and
632 MiB temporary space; the 3 GiB RAM, 512 MiB temporary-space and 8 GiB
workspace floors, 120 MiB growth cap and 180 s time cap were not crossed.

Evidence SHA-256:

| Artifact | SHA-256 |
| --- | --- |
| Representative two-frame ARGB stream (both builds) | `1dbdafdb0c9a51b8131ad7b25af43c4f0c83b76bd29d301ddb26b63d1fa9c951` |
| Aggregated benchmark summary | `dd2c89c5d9b8b817f0adda6c56c0ea450356a99b51e11f2730ce230550db51ce` |
| Timing pairs and repeated stream hashes | `1049ec8a8bec5fca3f1424ade6ebe8dd74cba2429bc160700f861ec482820a88` |
| Resource guard samples | `ada0ba155fc187c08e5c76e7a9237f818d09acf2619ac2594931e8a219f74d8b` |
| Protocol frozen before timing | `4fa3e039899f53cd3a5cb16fe23aeced15a02dac6d1ef836b9d61efbafc6a280` |
| Retained release benchmark evidence archive | `8e668eed6881b31f70566e362eab9741427fa6f692b3817360ff04d38d599e38` |
| Retained host test evidence archive | `db5b0fa7ce57913db9c0578bf987e914d9073533370737865f32400797b11378` |

These are fixed-scene **host software blit** results, not Files application
timings, native guest, compositor, GPU, physical-device, or OP9 results.
