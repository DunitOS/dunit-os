#!/usr/bin/env python3
"""Measure guest process RSS and verify live application snapshots."""

import argparse
import json
from pathlib import Path
import re
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
PAGE_BYTES = 4096
READY = "[TERM-007] Starting main loop"
COMPILE = "exec /system/bin/tcc /assets/tcc/rss_probe.c -o /tmp/rss-probe"
EXPECTED = {
    "baseline": (0, 0, 0),
    "reserved": (0, 0, 0),
    "sparse": (32, 0, 0),
    "protected": (32, 0, 32),
    "alias": (0, 32, 0),
    "released": (0, 0, 0),
}
RECORD = (
    r"\[USER-RSS\] pid=(\d+) owned=(\d+) borrowed=(\d+) inaccessible=(\d+)"
    r" page_tables=(\d+) pmm_free_bytes=(\d+)(?:\r?\n|$)"
)


def contract(stage):
    run = f"exec /tmp/rss-probe {stage}"
    compiled = "[EXEC] /system/bin/tcc returned code=0"
    exited = "[EXEC] /tmp/rss-probe returned code=0"
    return {
        "run": {
            "config": "limine_test_terminal.conf",
            "cmd": [COMPILE, run],
            "command_actions": {
                COMPILE: [{"wait_marker": compiled, "timeout": 60}],
                run: [{"wait_marker": exited, "timeout": 60}],
            },
        },
        "required": [
            READY, compiled, exited, f"[RSS-PROBE] stage={stage} passed", "[USER-RSS] pid=",
            "[PROCESS-RUN] VFS handles clean",
        ],
        "forbidden": [
            "[PANIC]", "[RSS-PROBE] FAIL", "[PROCESS-RUN] VFS handles leaked",
            {"marker": "[USER-FAULT]", "after": READY},
        ],
    }


def snapshot(serial):
    records = re.findall(RECORD, serial)
    if len(records) != 1 or serial.count("[USER-RSS]") != 1:
        raise ValueError("expected one complete RSS record")
    pid, owned, borrowed, inaccessible, tables, free = map(int, records[0])
    if not pid or not tables or not free or free % PAGE_BYTES or inaccessible > owned + borrowed:
        raise ValueError("invalid RSS snapshot")
    return {
        "pid": pid, "owned_pages": owned, "borrowed_pages": borrowed,
        "inaccessible_pages": inaccessible, "page_table_pages": tables, "pmm_free_bytes": free,
        "rss_bytes": (owned + borrowed) * PAGE_BYTES,
    }


def compare(results):
    baseline = results["baseline"]
    for stage, expected in EXPECTED.items():
        case = results[stage]
        delta = tuple(case[field] - baseline[field] for field in (
            "owned_pages", "borrowed_pages", "inaccessible_pages",
        ))
        if delta != expected:
            raise ValueError(f"{stage}: user leaf deltas {delta} differ from {expected}")
        case["rss_delta_bytes"] = case["rss_bytes"] - baseline["rss_bytes"]
        case["page_table_delta_pages"] = case["page_table_pages"] - baseline["page_table_pages"]
        case["pmm_used_delta_bytes"] = baseline["pmm_free_bytes"] - case["pmm_free_bytes"]
    for stage in ("reserved", "released"):
        if results[stage]["page_table_delta_pages"]:
            raise ValueError(f"{stage}: unexpected retained page tables")
    if results["protected"]["page_table_pages"] != results["sparse"]["page_table_pages"]:
        raise ValueError("PROT_NONE changed the page table count")


def raster_snapshots(serial):
    stages = ("start", "window", "live", "closed")
    segments = re.split(r"\[RASTER-RSS\] stage=(\w+)\r?\n", serial)
    if tuple(segments[1::2]) != stages or "[USER-RSS]" in segments[0]:
        raise ValueError("expected four ordered raster RSS checkpoints")
    results = {stage: snapshot(segment) for stage, segment in zip(stages, segments[2::2])}
    start, window, live, closed = (results[stage] for stage in stages)
    if len({case["pid"] for case in results.values()}) != 1:
        raise ValueError("raster RSS checkpoints must come from one process")
    if window["borrowed_pages"] <= start["borrowed_pages"] or live["borrowed_pages"] < window["borrowed_pages"]:
        raise ValueError("raster window must retain its shared buffers across checkpoints")
    if live["owned_pages"] <= window["owned_pages"] or closed["owned_pages"] >= live["owned_pages"]:
        raise ValueError("raster worker and pixel buffers must grow and release resident memory")
    if closed["borrowed_pages"] != start["borrowed_pages"]:
        raise ValueError("closing the raster window must release all shared mappings")
    return results


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    source = parser.add_mutually_exclusive_group()
    source.add_argument("--iso", type=Path, help="reuse a smoke ISO containing the RSS probe")
    source.add_argument("--raster-serial", type=Path, help="report snapshots from the raster RSS marker contract")
    parser.add_argument("--accel", choices=("tcg", "kvm"), default="tcg")
    parser.add_argument("--cpus", type=int, default=4)
    parser.add_argument("--output", type=Path, default=ROOT / "build/performance/op8-rss")
    args = parser.parse_args()
    if args.raster_serial:
        print(json.dumps(raster_snapshots(args.raster_serial.read_text()), indent=2))
        return
    iso = args.iso.resolve() if args.iso else None
    output = args.output.resolve()
    results = {}
    for stage in EXPECTED:
        folder = output / stage
        folder.mkdir(parents=True, exist_ok=True)
        markers = folder / "markers.json"
        markers.write_text(json.dumps(contract(stage), indent=2) + "\n")
        metadata = folder / "metadata.json"
        source = ["--iso", str(iso)] if iso is not None else ["--build"]
        subprocess.run([
            sys.executable, str(ROOT / "tools/qemu_test.py"), *source,
            "--markers-file", str(markers), "--workdir", str(folder),
            "--performance-record", str(metadata), "--qmp-transport", "stdio",
            "--accel", args.accel, "--cpus", str(args.cpus), "--boot-timeout", "120",
            "--cmd-timeout", "70", "--timeout", "240",
        ], cwd=ROOT, check=True)
        if iso is None:
            iso = ROOT / "build/microkernel.iso"
        result = snapshot((folder / "qemu-serial.full.log").read_text())
        result["metadata"] = json.loads(metadata.read_text())
        results[stage] = result
    compare(results)
    (output / "results.json").write_text(json.dumps(results, indent=2) + "\n")


if __name__ == "__main__":
    main()
