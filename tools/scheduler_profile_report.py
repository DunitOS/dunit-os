#!/usr/bin/env python3
"""Validate the scheduler workload and summarize its CPU-local samples."""
import argparse
import json
from pathlib import Path
import re
import statistics

from performance_metadata import guest_cpu_state


def wake_percentile(buckets, percentile):
    threshold = (sum(buckets) * percentile + 99) // 100
    cumulative = 0
    for index, count in enumerate(buckets):
        cumulative += count
        if cumulative >= threshold:
            return {
                "from_us": 0 if index == 0 else 1 << (index - 1),
                "below_us": None if index == len(buckets) - 1 else 1 << index,
            }
    raise ValueError("missing wake latency samples")


def parse(serial):
    cpus = guest_cpu_state(serial)["dispatch_cpus"]
    if serial.count("[USER-FAULT]") != (5 if cpus == 1 else 6):
        raise ValueError("unexpected fault count in the smoke kernel")

    grouped = {0: [], 1: []}
    trial_pattern = r"\[SCHED-BENCH\] profile=([01]) trial=(\d+) span_ns=(\d+) checksum=(\d+)"
    for mode, trial, elapsed, checksum in re.findall(trial_pattern, serial):
        trials = grouped[int(mode)]
        if len(trials) != int(trial) or int(elapsed) <= 0 or int(checksum) != 68722622464:
            raise ValueError("invalid scheduler throughput trial")
        trials.append(int(elapsed))
    if any(len(trials) != 6 for trials in grouped.values()):
        raise ValueError("expected one warmup and five measured trials per mode")

    rows = []
    for line in re.findall(r"^\[SCHED-PROFILE\] (.+)$", serial, flags=re.MULTILINE):
        fields = dict(field.split("=", 1) for field in line.split())
        buckets = list(map(int, fields.pop("wake_bins").split(",")))
        row = {key: int(value) for key, value in fields.items()}
        if len(buckets) != 21 or any(count < 0 for count in buckets):
            raise ValueError("invalid wake histogram")
        if not 0 <= row["migrations"] <= row["runs"] or (cpus == 1 and row["migrations"]):
            raise ValueError("invalid migration count")
        if not 0 <= row["contended"] <= row["queue_samples"] <= row["queue_attempts"]:
            raise ValueError("invalid queue sample counts")
        if row["runs"] <= 0 or row["hal_tsc"] <= 0 or not 0 < row["queue_samples"]:
            raise ValueError("missing dispatch or queue profile data")
        rows.append({**row, "wake_bins": buckets})
    if sorted(row["cpu"] for row in rows) != list(range(cpus)):
        raise ValueError("missing or duplicate per-CPU samples")

    wakes = [sum(values) for values in zip(*(row["wake_bins"] for row in rows))]
    if sum(wakes) < 32:
        raise ValueError("incomplete wake observations")
    medians = [statistics.median(grouped[mode][1:]) for mode in (0, 1)]
    queue_samples = sum(row["queue_samples"] for row in rows)
    return {
        "dispatch_cpus": cpus,
        "span_baseline_ns": grouped[0],
        "span_profiled_ns": grouped[1],
        "median_baseline_ns": medians[0],
        "median_profiled_ns": medians[1],
        "profile_overhead_percent": 100 * (medians[1] / medians[0] - 1),
        "wake_count": sum(wakes),
        "wake_p50": wake_percentile(wakes, 50),
        "wake_p95": wake_percentile(wakes, 95),
        "wake_p99": wake_percentile(wakes, 99),
        "wake_max_ns": max(row["wake_max_ns"] for row in rows),
        "queue_contended_percent": 100 * sum(row["contended"] for row in rows) / queue_samples,
        "queue_mean_wait_tsc": sum(row["wait_tsc"] for row in rows) / queue_samples,
        "queue_mean_hold_tsc": sum(row["hold_tsc"] for row in rows) / queue_samples,
        "migration_percent": 100 * sum(row["migrations"] for row in rows) / sum(row["runs"] for row in rows),
        "per_cpu": rows,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("serial", type=Path)
    args = parser.parse_args()
    print(json.dumps(parse(args.serial.read_text()), indent=2))


if __name__ == "__main__":
    main()
