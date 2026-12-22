# Desktop cadence histogram consistency

The compositor records work and publication-gap times in ceil-millisecond
histograms with 65 buckets. Bucket 64 includes every duration above 63 ms.
The host validates the last populated bucket against the exact maximum that
accompanied it. An empty histogram must report a zero maximum. This matters
when the reference uses the exact maximum as an upper bound because a
percentile fell in the overflow bucket: a low inconsistent maximum must not
make that sample look fast.

Repeated trace fields are rejected, rather than silently treating the last
value as authoritative. The parser still tolerates the one unfinished final
server window that can occur as the emulator shuts down.

Host regressions exercise exact bucket edges, valid overflow, impossible
maxima and duplicate fields. The 90 saved work/gap histogram windows in the
[historical desktop reference](op0-desktop-kvm-2026-12-06.json) satisfy the same
maximum checks. These are validity checks, not new guest measurements or
changes to the timing budgets.
