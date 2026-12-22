#!/usr/bin/env python3
"""Check that the raw desktop cadence clock evidence is internally consistent."""
import json
from pathlib import Path
import unittest

from dwm_cadence import (
    BINS, REFERENCE_FRAME_INTERVAL_MS, RESOLUTIONS, check_reference_counters, contract,
    histogram_matches_max, minimum_drag_input_ns, read_windows, summarize_windows,
)


def histogram(bucket=None, count=0):
    bins = [0] * BINS
    if bucket is not None:
        bins[bucket] = count
    return bins


def row(seq=0, *, work_ns=16_000_000, gap_ns=0, work_bucket=16, gap_bucket=None):
    work = ",".join(map(str, histogram(work_bucket, 128)))
    gaps = ",".join(map(str, histogram(gap_bucket, 1)))
    presented = 2 if gap_bucket is not None else 0
    return (
        f"[PERF-SERVER] seq={seq} frames=128 pointer=0 lost=0 present_pixels=0 clock_failures=0\n"
        f"[PERF-CADENCE] seq={seq} frames=128 presented={presented} work_late=0 gaps_over_two_periods=0 "
        f"work_max_ns={work_ns} gap_max_ns={gap_ns} work_bins={work} gap_bins={gaps}\n"
    )


class CadenceRawContract(unittest.TestCase):
    def test_exact_bucket_boundary_and_valid_overflow(self):
        normal = read_windows(row())
        self.assertEqual(normal[0]["work_max_ns"], 16_000_000)
        overflow = read_windows(row(work_ns=63_000_001, work_bucket=64, gap_ns=70100000, gap_bucket=64))
        summary = summarize_windows(overflow)
        self.assertIsNone(summary["work"]["p95_upper_ms"])
        self.assertEqual(summary["work"]["max_ns"], 63_000_001)
        self.assertEqual(summary["gap"]["max_ns"], 70_100_000)

    def test_an_impossible_maximum_cannot_hide_work_or_gap_overflow(self):
        invalid = (
            row(work_ns=1_000_000, work_bucket=64),
            row(work_ns=63_000_000, work_bucket=64),
            row(work_ns=16_000_001),
            row(gap_ns=16_000_001, gap_bucket=2),
            row(gap_ns=1),
            row(gap_ns=-1),
            row(work_ns=1 << 64, work_bucket=64),
        )
        for telemetry in invalid:
            with self.subTest(telemetry=telemetry):
                with self.assertRaisesRegex(ValueError, "histogram does not match"):
                    read_windows(telemetry)

    def test_duplicate_keys_cannot_replace_valid_telemetry(self):
        for telemetry in (
            row().replace("pointer=0", "pointer=1 pointer=0"),
            row().replace("work_max_ns=16000000", "work_max_ns=1 work_max_ns=16000000"),
        ):
            with self.subTest(telemetry=telemetry):
                with self.assertRaisesRegex(ValueError, "duplicate field"):
                    read_windows(telemetry)

    def test_partial_final_server_and_no_gap_samples_remain_valid(self):
        complete = row(gap_ns=0, gap_bucket=0)
        final_server = row(seq=1).splitlines(keepends=True)[0]
        self.assertEqual(len(read_windows(complete + final_server)), 1)
        self.assertEqual(read_windows(complete)[0]["gap_bins"][0], 1)
        self.assertEqual(read_windows(row())[0]["gap_max_ns"], 0)

    def test_fixed_drag_late_cuts_match_strict_greater_than_boundaries(self):
        exact = read_windows(row(gap_ns=32_000_000, gap_bucket=32))[0]
        check_reference_counters(exact)
        above = read_windows(row(work_ns=16_000_001, work_bucket=17,
                                 gap_ns=32_000_001, gap_bucket=33))[0]
        # The generic parser above still accepts custom-period counters.
        with self.assertRaisesRegex(ValueError, "late counters disagree"):
            check_reference_counters(above)
        above["work_late"] = 128
        with self.assertRaisesRegex(ValueError, "late counters disagree"):
            check_reference_counters(above)
        above["gaps_over_two_periods"] = 1
        check_reference_counters(above)

    def test_historical_cadence_histograms_keep_their_exact_maxima(self):
        archive = Path(__file__).resolve().parents[1] / "docs/performance/op0-desktop-kvm-2026-12-06.json"

        def windows(value):
            if isinstance(value, dict):
                if "work_bins" in value and "gap_bins" in value:
                    yield value
                for item in value.values():
                    yield from windows(item)
            elif isinstance(value, list):
                for item in value:
                    yield from windows(item)

        data = json.loads(archive.read_text())
        self.assertEqual(data["frame_interval_ms"], REFERENCE_FRAME_INTERVAL_MS)
        for resolution in RESOLUTIONS.values():
            bound = minimum_drag_input_ns(contract(archive.parent, resolution)["run"]["actions"])
            self.assertEqual(bound, 8_160_000_000)
            for group in data["runs"].values():
                for boot in group:
                    self.assertGreaterEqual(boot["input_wall_ns"], bound)
        archived = list(windows(data))
        self.assertEqual(len(archived), 90)
        for window in archived:
            for channel in ("work", "gap"):
                self.assertTrue(histogram_matches_max(window[f"{channel}_bins"], window[f"{channel}_max_ns"]))
            check_reference_counters(window)


if __name__ == "__main__":
    unittest.main()
