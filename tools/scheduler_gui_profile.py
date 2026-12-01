#!/usr/bin/env python3
"""Measure one input-to-frame-ack scene with six runnable background workers."""
import argparse
import json
from pathlib import Path
import re
import statistics
import subprocess
import sys

from dunit_cli import ROOT

EVENTS = 125
WARMUP = 5


def contract(cpus):
    actions = [
        {"wait_marker": "gui_server: desktop ready", "timeout": 60},
        {"wait_marker": "[OP5-GUI] ready workers=6", "timeout": 30},
    ]
    for index in range(1, EVENTS + 1):
        label = f"key-{index:03}"
        actions.extend([
            {"measure_start": label},
            {"execute": "input-send-event", "arguments": {"events": [
                {"type": "key", "data": {"down": pressed, "key": {"type": "qcode", "data": "a"}}}
                for pressed in (True, False)
            ]}},
            {"wait_marker": f"[OP5-GUI] published={index:03}", "poll_ms": 1, "timeout": 3},
            {"measure_end": label},
        ])
    actions.append({"wait_marker": f"[OP5-GUI] completed keys={EVENTS}", "timeout": 15})
    launch = "exec /app/gui_server"
    topology = (
        "[SMP] hardware_online=1 scheduler=up dispatch_cpus=1"
        if cpus == 1 else f"[SMP-DISPATCH] dispatch_cpus={cpus}"
    )
    return {
        "run": {
            "image_profile": "dwm",
            "cmd": ["exec /app/setup import-desktop /sdk-scheduler-latency.toml", launch],
            "command_actions": {launch: actions},
        },
        "required": [
            "[TERM-007] Starting main loop",
            topology,
            "gui_server: [display] resolution set to 1920x1080",
            "[OP5-GUI] ready workers=6",
            f"[OP5-GUI] completed keys={EVENTS}",
        ],
        "forbidden": ["[PANIC]", "[USER-FAULT]", "application failed:", "[SDK] PANIC:"],
    }


def summarize(folder):
    timing = (folder / "run.log").read_text()
    serial = (folder / "qemu-serial.full.log").read_text()
    events = [json.loads(line) for line in re.findall(r"^\[INPUT-TIMING\] (.+)", timing, re.M)]
    if [event["phase"] for event in events] != [f"key-{i:03}" for i in range(1, EVENTS + 1)]:
        raise ValueError("missing, extra or out-of-order timing markers")
    if list(map(int, re.findall(r"\[OP5-GUI\] published=(\d+)", serial))) != list(range(1, EVENTS + 1)):
        raise ValueError("missing, extra or out-of-order publications")
    compositor = [
        {key: int(value) for key, value in re.findall(r"(\w+)=(\d+)", line)}
        for line in re.findall(r"\[PERF-SERVER\] (.+)", serial)
    ]
    if not compositor or any(row["clock_failures"] for row in compositor):
        raise ValueError("incomplete compositor timing")
    if sum(row["keys"] for row in compositor) < EVENTS:
        raise ValueError("compositor timing did not cover the measured keystrokes")
    measured = sorted(event["wall_ns"] / 1e6 for event in events[WARMUP:])
    result = {
        "metric": "host QMP injection to guest FRAME_DONE diagnostic",
        "samples": len(measured),
        "p50_ms": statistics.median(measured),
        "p95_ms": measured[(95 * len(measured) + 99) // 100 - 1],
        "p99_ms": measured[(99 * len(measured) + 99) // 100 - 1],
        "max_ms": measured[-1],
        "compositor_max_work_ms": max(row["max_work_ms"] for row in compositor),
    }
    (folder / "latency.json").write_text(json.dumps(result, indent=2) + "\n")
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--cpus", type=int, choices=(2, 4, 8), default=4)
    parser.add_argument("--reuse-image", action="store_true")
    args = parser.parse_args()
    folder = args.output.resolve()
    folder.mkdir(parents=True, exist_ok=True)
    markers = folder / "markers.json"
    markers.write_text(json.dumps(contract(args.cpus), indent=2) + "\n")
    command = [
        sys.executable, str(ROOT / "tools/test_sdk_gui_fixture.py"), "scheduler_latency",
        "--markers-file", str(markers), "--run-dir", str(folder),
        "--accel", "kvm", "--cpus", str(args.cpus),
    ]
    if args.reuse_image:
        command.append("--reuse-image")
    with (folder / "run.log").open("w") as log:
        subprocess.run(command, cwd=ROOT, stdout=log, stderr=subprocess.STDOUT, check=True)
    print(json.dumps(summarize(folder), indent=2))


if __name__ == "__main__":
    main()
