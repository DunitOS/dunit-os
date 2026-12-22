#!/usr/bin/env python3
"""Check OP9 CPU timing aggregation using measurements without launching QEMU."""

import json
from pathlib import Path
from statistics import median
import unittest

from smp_scaling_bench import summarize


def boot(fixed, jobs, ready=12):
    # Deliberately extreme warmups distinguish timed from all samples.
    return {
        "trials": [{"scene": scene, "trial": i, "elapsed_ns": elapsed}
                   for scene, series in (("fixed", fixed), ("jobs", jobs))
                   for i, elapsed in enumerate((99_000_000_000, *series))],
        "metadata": {"measurements": {"launch_to_ready_wall_ms": ready}},
    }


class ScalingSummary(unittest.TestCase):
    def test_separates_pooled_timings_from_per_boot_dispersion(self):
        results = {4: [boot([1, 2, 3, 100, 101], [100_000_000] * 5),
                       boot([4, 5, 50, 51, 52], [200_000_000] * 5, ready=13)]}
        row = summarize(results, "tcg", "dispatch")[4]
        self.assertEqual(row["fixed_median_ns"], 27.5)
        self.assertEqual(row["fixed_range_ns"], [1, 101])
        self.assertEqual(row["boot_ready_ms"], [12, 13])
        self.assertNotIn("speedup", row)
        boots = row["between_boots"]
        self.assertEqual(boots["boots"], 2)
        self.assertEqual(boots["timed_trials_per_scene_per_boot"], 5)
        self.assertEqual(boots["fixed_elapsed_ns"], {
            "median": 26.5, "median_absolute_deviation": 23.5, "min": 3, "max": 50,
            "per_boot": [3, 50],
        })
        self.assertEqual(boots["independent_jobs_per_second"]["per_boot"], [40, 20])

    def test_parked_job_rate_uses_one_dispatch_cpu_not_online_cpus(self):
        row = summarize({4: [boot([1] * 5, [100_000_000] * 5)]}, "kvm", "parked")[4]
        self.assertEqual(row["between_boots"]["independent_jobs_per_second"]["per_boot"], [10])
        self.assertNotIn("speedup", row)

    def test_does_not_pool_incomplete_or_duplicate_boot_trials(self):
        samples = boot([1] * 5, [2] * 4)
        with self.assertRaisesRegex(ValueError, "expected 6 jobs trials"):
            summarize({4: [samples]}, "tcg", "dispatch")
        samples = boot([1] * 5, [2] * 5)
        samples["trials"][-1]["trial"] = 4
        with self.assertRaisesRegex(ValueError, "invalid CPU timing trial"):
            summarize({4: [samples]}, "tcg", "dispatch")

    def test_rejects_non_positive_or_non_integer_durations(self):
        for invalid in (False, 0, -1, 1.5, "1"):
            with self.subTest(invalid=invalid), self.assertRaisesRegex(ValueError, "invalid CPU timing trial"):
                summarize({4: [boot([1] * 5, [2] * 4 + [invalid])]}, "tcg", "dispatch")

    def test_reference_archive_existing_summary_is_unchanged(self):
        path = Path(__file__).resolve().parents[1] / "docs/performance/op9-cpu-kvm-tcg-2026-12-07.json"
        archive = json.loads(path.read_text(encoding="utf-8"))["series"]
        for series, mode, accel in (("kvm", "dispatch", "kvm"), ("tcg", "dispatch", "tcg"),
                                    ("parked", "parked", "kvm"), ("production", "production", "kvm")):
            with self.subTest(series=series):
                rows = archive[series]
                inputs = {int(n): [{"trials": b["trials"], "metadata": {"measurements": {
                    "launch_to_ready_wall_ms": b["boot_ready_ms"],
                }}} for b in boots] for n, boots in rows["boots"].items()}
                for n, summary in summarize(inputs, accel, mode).items():
                    between = summary.pop("between_boots")
                    self.assertEqual(summary, rows["summary"][str(n)])
                    self.assertEqual(between["boots"], len(inputs[n]))
                    self.assertEqual(between["fixed_elapsed_ns"]["per_boot"], [
                        median(t["elapsed_ns"] for t in b["trials"] if t["scene"] == "fixed" and t["trial"])
                        for b in inputs[n]
                    ])


if __name__ == "__main__":
    unittest.main()
