# Glyph cache eviction under pressure

The renderer keeps immutable masks by font, glyph and size. At an entry or
coverage-byte limit, the cache evicts exactly the least recently used entry.
It now builds a bounded heap snapshot only when eviction has no remaining
candidates. A hit updates the same map timestamp as before. If that entry was
in the snapshot, eviction discards its stale timestamp; entries touched or
inserted since the snapshot are newer than the remaining unchanged records.
The cache builds another snapshot only after consuming all remaining candidates.
The snapshot stores keys and timestamps, never extra masks; clearing or
replacing the font drops it.

Host tests compare the cached-mask identity, entry counts and coverage totals
with a literal LRU model through both limits, changed recency, empty and
oversized glyphs, and explicit clearing. The benchmark's before/after glyph
IDs, mask bytes, placement and final coverage totals are identical.

Seven alternating pairs used the bundled DejaVu Sans at 17 px on one pinned
logical CPU of the shared cloud host. The churn case used 640 distinct real
outline glyphs against the default 512-entry cache; the warm control reused the
same 36-character label. Each run warmed up before its five measured trials.

| Scene | Pooled median before → after | Lower candidate paired medians |
| --- | ---: | ---: |
| 640 distinct glyphs, full pass | 3.622 → 3.200 ms | 7/7 |
| Warm 36-character label | 0.290 → 0.288 µs | 4/7 |

The warm control ranges overlap. The churn ranges are 3.347–6.856 ms before
and 2.820–6.846 ms after; all trials including outliers are retained. The timing
is a host cache-pressure comparison, not native input latency or a physical
performance result.

Run `cargo run --locked --release --manifest-path runtime/dunit-text/Cargo.toml --example glyph_cache_bench`.
Add `-- --masks` for the binary glyph IDs, placements, coverage and cache totals.
[Raw paired trials and provenance](glyph-cache-pressure-2026-12-22.json)

[Native foreground correctness recipe](glyph-cache-native-pressure.md).
