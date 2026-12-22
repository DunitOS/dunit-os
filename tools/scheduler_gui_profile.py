#!/usr/bin/env python3
"""Measure input-to-frame-ack latency with six runnable background workers."""
import argparse
from bisect import bisect_right
import json
from pathlib import Path
import re
import statistics
import subprocess
import sys

from dunit_cli import ROOT
from dwm_cadence import read_windows

EVENTS = 125
WARMUP = 5
PEER_FRAMES = 240
PEER_READY = "[OP5-GUI-PEER] ready"
PEER_DONE = f"[OP5-GUI-PEER] completed frames={PEER_FRAMES}"


def click_window(x, y):
    # Move to the upper left to establish an origin for the relative pointer.
    steps = [{"relative_motion": {"x": -127, "y": -127, "repeat": 24, "interval": 0.01}}]
    for axis, value in (("x", x), ("y", y)):
        count, remainder = divmod(value, 127)
        if count:
            steps.append({"relative_motion": {axis: 127, "repeat": count, "interval": 0.025}})
        if remainder:
            steps.append({"relative_motion": {axis: remainder, "interval": 0.025}})
    for down in (True, False):
        steps.extend([
            {"execute": "input-send-event", "arguments": {"events": [
                {"type": "btn", "data": {"button": "left", "down": down}},
            ]}},
            {"delay_ms": 200},
        ])
    return steps


def key_event(name):
    return {"execute": "input-send-event", "arguments": {"events": [
        {"type": "key", "data": {"down": pressed, "key": {"type": "qcode", "data": name}}}
        for pressed in (True, False)
    ]}}


def contract(cpus, profiled=True, clients=1):
    actions = [
        {"wait_marker": "gui_server: desktop ready", "timeout": 60},
        {"wait_marker": "[OP5-GUI] ready workers=6", "timeout": 30},
    ]
    if clients == 2:
        actions.append({"wait_marker": PEER_READY, "timeout": 30})
        actions.extend(click_window(940, 180))
        actions.append(key_event("b"))
        actions.append({"wait_marker": "[OP5-GUI-PEER] published=001", "timeout": 5})
        actions.extend(click_window(240, 180))
    for index in range(1, EVENTS + 1):
        label = f"key-{index:03}"
        actions.extend([
            {"measure_start": label},
            key_event("a"),
            {"wait_marker": f"[OP5-GUI] published={index:03}", "poll_ms": 1, "timeout": 3},
            {"measure_end": label},
        ])
    actions.append({"wait_marker": f"[OP5-GUI] completed keys={EVENTS}", "timeout": 15})
    if clients == 2:
        actions.append({"wait_marker": PEER_DONE, "timeout": 60})
    # Let the final 128-frame diagnostics window finish before QEMU shuts down.
    actions.append({"delay_ms": 3000})
    launch = "exec /app/gui_server"
    topology = (
        "[SMP] hardware_online=1 scheduler=up dispatch_cpus=1"
        if cpus == 1 else f"[SMP-DISPATCH] dispatch_cpus={cpus}"
    )
    suffix = "-pair" if clients == 2 else ""
    if not profiled:
        suffix += "-unprofiled"
    config = f"/sdk-scheduler-latency{suffix}.toml"
    suite = {
        "run": {
            "image_profile": "dwm",
            "cmd": [f"exec /app/setup import-desktop {config}", launch],
            "command_actions": {launch: actions},
        },
        "required": [
            "[TERM-007] Starting main loop",
            topology,
            "gui_server: [display] resolution set to 1920x1080",
            "[OP5-GUI] ready workers=6",
            f"[OP5-GUI] completed keys={EVENTS}",
        ],
        "forbidden": [
            "[PANIC]", "[USER-FAULT]", "application failed:", "[SDK] PANIC:",
            "gui_server: FAIL", "gui_server: live client resized",
        ],
    }
    if clients == 2:
        suite["run"]["scheduler_latency_peer"] = True
        suite["required"] += [PEER_READY, PEER_DONE]
    if profiled:
        suite["required"].append("[PERF-SERVER]")
    else:
        suite["forbidden"] += ["[PERF-SERVER]", "[PERF-CADENCE]"]
    return suite


def primary_publications(serial):
    publications = list(re.finditer(r"\[OP5-GUI\] published=(\d+)\b", serial))
    if [int(publication[1]) for publication in publications] != list(range(1, EVENTS + 1)):
        raise ValueError("missing, extra or out-of-order publications")
    return publications


def peer_publications(serial, publications):
    acks = list(re.finditer(r"\[OP5-GUI-PEER\] published=(\d+)\b", serial))
    expected = [1, *range(8, PEER_FRAMES + 1, 8)]
    if [int(ack[1]) for ack in acks] != expected:
        raise ValueError("missing, extra or out-of-order peer frame progress")
    start, end = publications[WARMUP - 1].start(), publications[-1].start()
    done = [match.start() for match in re.finditer(re.escape(PEER_DONE) + r"\b", serial)]
    ready = [match.start() for match in re.finditer(re.escape(PEER_READY) + r"\b", serial)]
    if (len(ready) != 1 or ready[0] >= acks[0].start() or acks[0].start() >= start
            or len(done) != 1 or done[0] <= max(end, acks[-1].start())):
        raise ValueError("peer frame acknowledgements did not span the measured inputs")
    primary_offsets = [publication.start() for publication in publications]
    checkpoints = [
        {"peer_frames": int(ack[1]), "primary_keys": bisect_right(primary_offsets, ack.start())}
        for ack in acks
    ]
    # Check early, middle and late progress in the 120 measured keypresses.
    stride = (EVENTS - WARMUP) // 3
    for first in range(WARMUP, EVENTS, stride):
        if not any(first <= point["primary_keys"] < first + stride for point in checkpoints):
            raise ValueError("peer did not acknowledge frames throughout the measured inputs")
    return {"frames": PEER_FRAMES, "checkpoints": checkpoints}


def parse_evidence(timing, serial, *, profiled, clients):
    """Derive loaded input and work observations from the retained raw streams."""
    events = [json.loads(line) for line in re.findall(r"^\[INPUT-TIMING\] (.+)", timing, re.M)]
    if (any(not isinstance(event, dict) for event in events)
            or [event.get("phase") for event in events] != [f"key-{i:03}" for i in range(1, EVENTS + 1)]):
        raise ValueError("missing, extra or out-of-order timing markers")
    if any(type(event.get("wall_ns")) is not int or event["wall_ns"] <= 0 for event in events):
        raise ValueError("invalid input timing wall time")
    publications = primary_publications(serial)
    windows = read_windows(serial)
    compositor = [window["server"] for window in windows]
    if profiled and not compositor:
        raise ValueError("incomplete compositor timing")
    if profiled and sum(row["keys"] for row in compositor) < EVENTS:
        raise ValueError("compositor timing did not cover the measured keystrokes")
    if not profiled and compositor:
        raise ValueError("the unprofiled scene emitted timing counters")
    samples = [event["wall_ns"] for event in events[WARMUP:]]
    measured = sorted(value / 1e6 for value in samples)
    result = {
        "metric": "host QMP injection to guest FRAME_DONE diagnostic",
        "profiled": profiled,
        "samples": len(measured),
        "samples_ns": samples,
        "p50_ms": statistics.median(measured),
        "p95_ms": measured[(95 * len(measured) + 99) // 100 - 1],
        "p99_ms": measured[(99 * len(measured) + 99) // 100 - 1],
        "max_ms": measured[-1],
        "compositor_max_work_ms": max((row["max_work_ms"] for row in compositor), default=None),
        "compositor_max_work_ns": max((window["work_max_ns"] for window in windows), default=None),
        "compositor_windows": windows,
    }
    if clients == 2:
        result["peer"] = peer_publications(serial, publications)
    return result


def summarize(folder, profiled=True, clients=1):
    result = parse_evidence((folder / "run.log").read_text(),
                            (folder / "qemu-serial.full.log").read_text(),
                            profiled=profiled, clients=clients)
    (folder / "latency.json").write_text(json.dumps(result, indent=2) + "\n")
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--cpus", type=int, choices=(2, 4, 8), default=4)
    parser.add_argument("--clients", type=int, choices=(1, 2), default=1,
                        help="number of GUI clients publishing during the input workload")
    image = parser.add_mutually_exclusive_group()
    image.add_argument("--reuse-image", action="store_true")
    image.add_argument("--iso", type=Path, help="use an existing scheduler latency fixture")
    parser.add_argument("--pin-vcpus", help="comma-separated host CPU IDs in guest order")
    parser.add_argument("--profile", choices=("on", "off"), default="on")
    parser.add_argument("--qmp-transport", choices=("unix", "stdio"), default="stdio")
    args = parser.parse_args()
    folder = args.output.resolve()
    folder.mkdir(parents=True, exist_ok=True)
    markers = folder / "markers.json"
    profiled = args.profile == "on"
    markers.write_text(json.dumps(contract(args.cpus, profiled, args.clients), indent=2) + "\n")
    command = [
        sys.executable, str(ROOT / "tools/test_sdk_gui_fixture.py"), "scheduler_latency",
        "--markers-file", str(markers), "--run-dir", str(folder),
        "--accel", "kvm", "--cpus", str(args.cpus), "--qmp-transport", args.qmp_transport,
    ]
    if args.reuse_image:
        command.append("--reuse-image")
    if args.iso:
        command += ["--iso", str(args.iso.resolve())]
    if args.pin_vcpus:
        command += ["--pin-vcpus", args.pin_vcpus]
    with (folder / "run.log").open("w") as log:
        subprocess.run(command, cwd=ROOT, stdout=log, stderr=subprocess.STDOUT, check=True)
    result = summarize(folder, profiled, args.clients)
    print(f"{result['samples']} samples: p95 {result['p95_ms']:.2f} ms, "
          f"p99 {result['p99_ms']:.2f} ms")


if __name__ == "__main__":
    main()
