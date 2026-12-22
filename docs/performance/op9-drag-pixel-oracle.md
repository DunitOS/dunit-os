# Desktop drag pixel oracle

For the cadence fixture, the Calculator's interior patch must appear exactly
288 pixels to the right after dragging. It must disappear from the original
position and the destination patch must change from its **before** capture.
The extra comparison rules out a stationary duplicate at the destination
that merely looks like the displaced patch.

Host tests exercise the precise displacement and reject an unchanged duplicate,
a residual source, and a one-pixel offset. They use synthetic PPMs at the
supported scene resolutions, not new guest measurements. Historical cadence
reports retain their original scope; a recheck of this condition needs the
original before/after PPM pair, not just the stored crop hashes.

The integrated reference replays each saved drag boot's serial cadence, QMP
input duration and both PPMs before applying the existing budgets. It rejects
per-boot or series reports that disagree with the replay, and the input
duration must cover the planned motion sleeps. Only this fixed 16 ms fixture
checks late counters against the corresponding 16 and 32 ms
histogram cuts; other callers still use the generic cadence parser. This does
not independently attest the effective settings of a custom input ISO or
requalify historical runs without the original screenshots and logs.
