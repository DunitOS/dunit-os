#!/usr/bin/env python3
"""Measure MemFS stat latency while a guest thread writes to DunitFS."""

import argparse
import json
from pathlib import Path
import re
import shutil
from statistics import median
import subprocess
import sys
import tempfile

from dunitfs_bench import DISK_DEVICES, disk_args

ROOT = Path(__file__).resolve().parents[1]
READY = "[TERM-007] Starting main loop"
COMPILE = "exec /system/bin/tcc /assets/tcc/performance_vfs_load.c -o /tmp/vfs-load"
RUN = "exec /tmp/vfs-load"
RECORD = (
    r"\[VFS-LOAD\] mode=(idle|loaded) trial=(\d+) samples=(\d+) overlap=(\d+)"
    r" p95_ns=(\d+) p99_ns=(\d+) max_ns=(\d+) overlap_p99_ns=(\d+)"
    r"(?: waiter_overlap=(\d+))?(?:\r?\n|$)"
)


def contract(path_waiter=False, bus="ahci"):
    run = f"{RUN} path-waiter" if path_waiter else RUN
    return {
        "run": {"cmd": [COMPILE, run], "command_actions": {
            COMPILE: [{"wait_marker": "[EXEC] /system/bin/tcc returned code=", "timeout": 60}],
            run: [{"wait_marker": "[EXEC] /tmp/vfs-load returned code=", "timeout": 90}],
        }},
        "required": [READY, f"[DUNITFS] auto-mounted {DISK_DEVICES[bus]}", "[DUNITFS-V2] persist reboot verified",
                     "[EXEC] /system/bin/tcc returned code=0", "[EXEC] /tmp/vfs-load returned code=0",
                     "[VFS-LOAD] lookup and disk contents verified", "[PROCESS-RUN] VFS handles clean"],
        "forbidden": ["[PANIC]", "[VFS-LOAD] FAIL", "[PROCESS-RUN] VFS handles leaked",
                      {"marker": "[USER-FAULT]", "after": READY}],
    }


def summarize(serial, path_waiter=False):
    records = re.findall(RECORD, serial)
    if len(records) != 12 or serial.count("[VFS-LOAD] mode=") != len(records):
        raise ValueError("expected 12 complete VFS latency records")
    results = {"idle": [], "loaded": []}
    for mode, *counts in records:
        trial, samples, overlap, p95, p99, maximum, overlap_p99 = map(int, counts[:-1])
        waiter_overlap = int(counts[-1] or 0)
        trials = results[mode]
        if (trial != len(trials) or samples != 8192 or not 0 < p95 <= p99 <= maximum
                or not 0 <= overlap <= samples or not 0 <= overlap_p99 <= maximum
                or bool(overlap) != (mode == "loaded") or bool(overlap) != bool(overlap_p99)
                or not 0 <= waiter_overlap <= 64
                or bool(waiter_overlap) != (path_waiter and mode == "loaded")):
            raise ValueError(f"invalid VFS latency record {mode, counts}")
        trials.append({"trial": trial, "samples": samples, "overlap": overlap, "p95_ns": p95,
                       "p99_ns": p99, "max_ns": maximum, "overlap_p99_ns": overlap_p99,
                       "waiter_overlap": waiter_overlap})
    if any(len(trials) != 6 for trials in results.values()):
        raise ValueError("expected six trials for each load")
    return {mode: {"trials": trials, "medians": {
        key: median(trial[key] for trial in trials[1:])
        for key in ("overlap", "p95_ns", "p99_ns", "max_ns", "overlap_p99_ns", "waiter_overlap")
    }} for mode, trials in results.items()}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--iso", required=True, type=Path)
    parser.add_argument("--disk", required=True, type=Path, help="prepared scratch image from dunitfs_bench.py")
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--cpus", type=int, default=4)
    parser.add_argument("--accel", choices=("tcg", "kvm"), default="tcg")
    parser.add_argument("--bus", choices=DISK_DEVICES, default="ahci")
    parser.add_argument("--path-waiter", action="store_true", help="also stat the DunitFS file while it is written")
    args = parser.parse_args()
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)
    markers = output / "markers.json"
    markers.write_text(json.dumps(contract(args.path_waiter, args.bus), indent=2) + "\n")
    with tempfile.TemporaryDirectory(prefix="scratch-", dir=output) as scratch:
        disk = Path(scratch) / "dunitfs.img"
        shutil.copyfile(args.disk, disk)
        subprocess.run([
            sys.executable, str(ROOT / "tools/qemu_test.py"), "--iso", str(args.iso.resolve()),
            *disk_args(args.bus, disk),
            "--markers-file", str(markers), "--workdir", str(output),
            "--performance-record", str(output / "metadata.json"), "--qmp-transport", "stdio",
            "--accel", args.accel, "--cpus", str(args.cpus), "--boot-timeout", "150",
            "--cmd-timeout", "100", "--timeout", "260",
        ], cwd=ROOT, check=True)
    results = summarize((output / "qemu-serial.full.log").read_text(), args.path_waiter)
    (output / "results.json").write_text(json.dumps(results, indent=2) + "\n")


if __name__ == "__main__":
    main()
