#!/usr/bin/env python3
"""Measure OP0 fixed work and UI scenarios on one or more guest boots."""

import argparse
import copy
import json
import math
from pathlib import Path
import re
import statistics
import subprocess
import sys
from dunit_cli import ROOT
from performance_metadata import digest
from scheduler_profile_report import wake_percentile
from sdk_latency_report import parse_phases

UI_TRIALS = {
    "wheel": (1, 2, 3, 5, 6, 7),
    "short": range(1, 7),
    "long": range(1, 7),
    "drag": range(1, 7),
}


def replace(value, old, new):
    if isinstance(value, str):
        return value.replace(old, new)
    if isinstance(value, list):
        return [replace(x, old, new) for x in value]
    if isinstance(value, dict):
        return {k: replace(v, old, new) for k, v in value.items()}
    return value


def contract(pipeline=False, batch_input=False):
    d = json.loads((ROOT / "tools/sdk_latency_markers.json").read_text())
    actions = d["run"]["command_actions"]["exec /app/gui_server"]
    blocks = {}
    for i, a in enumerate(actions):
        marker = a.get("wait_marker", "")
        if re.fullmatch(r"\[PERF\] \w+-\d+ setup", marker):
            label = marker.split()[1]
            end = next(
                j
                for j in range(i, len(actions))
                if actions[j].get("measure_end")
                == ("wheel-burst" if label == "wheel-4" else label)
            )
            blocks[label] = copy.deepcopy(actions[i - 2 : end + 1])
    expanded = copy.deepcopy(actions[:2])
    for mode in ("wheel", "short", "long", "drag"):
        for trial in (range(1, 8) if mode == "wheel" else range(1, 7)):
            if f"{mode}-{trial}" in blocks:
                expanded += blocks[f"{mode}-{trial}"]
            else:
                expanded += replace(blocks[f"{mode}-3"], f"{mode}-3", f"{mode}-{trial}")
    burst_end = next(
        i for i, a in enumerate(actions) if a.get("measure_end") == "wheel-burst"
    )
    expanded += copy.deepcopy(actions[burst_end + 1 :])
    d["run"]["image_profile"] = "full"
    d["run"]["fixture_release_profile"] = "size"
    d["run"]["batch_input"] = batch_input
    d["run"]["command_actions"]["exec /app/gui_server"] = expanded
    d["run"]["cmd"][:0] = [
        "exec /system/bin/tcc /assets/tcc/performance.c -o /tmp/performance",
        "exec /tmp/performance",
    ]
    d["required"] += ["[PERF-CORE] all checks passed"]
    d["forbidden"] += [
        {"marker": "[USER-FAULT]", "after": "[PERF-CORE] start"},
        "tcc: error",
    ]
    if pipeline:
        d["run"]["pipeline_profile"] = True
        d["required"] += [f"[PIPELINE] queue={name}" for name in ("keyboard", "pointer", "ipc")]
        d["required"] += ["[PIPELINE] begin OK", "[PIPELINE] report OK", "[PERF-SERVER] seq=0"]
    return d


def stats(values):
    ordered = sorted(values)
    return {
        "samples": len(values),
        "p50": statistics.median(values),
        "p95": ordered[math.ceil(len(values) * 0.95) - 1],
        "p99": ordered[math.ceil(len(values) * 0.99) - 1],
        "min": min(values),
        "max": max(values),
        "raw": values,
        "tails": "empirical nearest rank; five trials do not establish an event-latency SLA",
    }


def pipeline_stats(serial, cpus):
    queues = {}
    for name, depth, overflow, total, maximum, bins in re.findall(
        r"\[PIPELINE\] queue=(\w+) depth_max=(\d+) overflow=(\d+) "
        r"total_ns=(\d+) max_ns=(\d+) bins=([\d,]+)", serial
    ):
        values = [int(value) for value in bins.split(",")]
        if len(values) != 21 or not sum(values) or name in queues:
            raise ValueError(f"invalid {name} queue histogram")
        queues[name] = {
            "samples": sum(values), "peak": int(depth), "overflow": int(overflow),
            "total_ns": int(total), "max_ns": int(maximum),
            "p95": wake_percentile(values, 95), "p99": wake_percentile(values, 99),
            "bins": values,
        }
    wake_bins = {}
    for cpu, bins in re.findall(r"\[SCHED-PROFILE\] cpu=(\d+).* wake_bins=([\d,]+)", serial):
        values = [int(value) for value in bins.split(",")]
        if len(values) != 21 or int(cpu) in wake_bins:
            raise ValueError(f"invalid CPU {cpu} wake histogram")
        wake_bins[int(cpu)] = values
    if set(queues) != {"keyboard", "pointer", "ipc"} or set(wake_bins) != set(range(cpus)):
        raise ValueError("incomplete input and scheduling profiles")
    wakes = [sum(values) for values in zip(*wake_bins.values(), strict=True)]
    server = [
        {key: int(value) for key, value in re.findall(r"(\w+)=(\d+)", line)}
        for line in re.findall(r"\[PERF-SERVER\] (.+)", serial)
    ]
    if not sum(wakes) or not server or any(row["clock_failures"] for row in server):
        raise ValueError("missing wake samples or compositor timings")
    return {
        "queues": queues, "wake_samples": sum(wakes), "wake_bins": wakes,
        "wake_p95": wake_percentile(wakes, 95), "wake_p99": wake_percentile(wakes, 99),
        "compositor_intervals": server,
    }


def report(folder, strict=False):
    folder = Path(folder)
    timing = folder / "timing.log"
    serial = folder / "qemu-serial.full.log"
    phases = parse_phases(timing, serial)
    if strict:
        expected = {f"{scene}-{n}" for scene, numbers in UI_TRIALS.items() for n in numbers}
        if set(phases) != expected | {"wheel-burst"}:
            raise ValueError(f"{folder}: incomplete or unexpected input scenes")
        if any(
            not trial.get("commits") or trial["commits"] != trial.get("completed_frames")
            for trial in phases.values()
        ):
            raise ValueError(f"{folder}: missing SDK metrics or frame completions")
    scenes = {}
    for mode, numbers in UI_TRIALS.items():
        labels = [f"{mode}-{n}" for n in numbers[1:]]
        scenes[mode] = {
            "stream_completion_ms": stats([phases[k]["wall_ms"] for k in labels]),
            "trials": [phases[k] for k in labels],
            "warmup": phases[f"{mode}-1"],
            "physical_input_to_photon": None,
        }
    scenes["wheel-burst"] = phases["wheel-burst"]
    core = {}
    for raw in serial.read_text().splitlines():
        if "[PERF-CORE] {" in raw:
            item = json.loads(raw[raw.index("{") :])
            scene = item["scene"]
            trial = item["trial"]
            group = core.setdefault(scene, {})
            if trial in group:
                raise ValueError("duplicate core trial")
            group[trial] = item
    if set(core) != {"cpu-1", "cpu-2", "cpu-4", "cpu-8", "allocator", "memfs-io"}:
        raise ValueError("missing core scenes")
    metadata = json.loads((folder / "metadata.json").read_text())
    for scene, trials in core.items():
        if set(trials) != set(range(6)):
            raise ValueError("missing core trials")
        expected = {
            "cpu-1": (4194304, 9007160971231232),
            "cpu-2": (4194304, 9007160971231232),
            "cpu-4": (4194304, 9007160971231232),
            "cpu-8": (4194304, 9007160971231232),
            "allocator": (16777216, 528482304),
            "memfs-io": (2097152, 7340032),
        }[scene]
        if any((v["work_units"], v["checksum"]) != expected for v in trials.values()):
            raise ValueError("incorrect fixed work")
        core[scene] = {
            "guest_elapsed_ms": stats(
                [trials[n]["elapsed_ns"] / 1e6 for n in range(1, 6)]
            ),
            "clock_resolution_ms": (metadata["clock"]["guest_resolution_ns"] / 1e6 if metadata["clock"]["guest_resolution_ns"] is not None else None),
            "irq_off_may_undercount": metadata["clock"]["guest_source"] != "hpet",
            "trials": list(trials.values()),
        }
    if not metadata["result"]["ok"]:
        raise ValueError("failed QEMU metadata")
    result = {
        "schema_version": 1,
        "metadata": metadata,
        "ui": scenes,
        "core": core,
        "unmeasured": [
            "guest CPU accounting",
            "physical scanout",
            "per-event p95/p99",
            "KVM scaling",
            "allocation counts",
            "kernel pointer queue occupancy",
            "IPC microbenchmark",
        ],
        "interpretation": "UI times include injection and polling. Core times are guest monotonic elapsed durations. Consult guest metadata for dispatch CPU counts.",
    }
    serial_text = serial.read_text()
    if "[PIPELINE] begin OK" in serial_text:
        if "[PIPELINE] report OK" not in serial_text:
            raise ValueError("unfinished pipeline profile")
        if any(
            not trial.get("commits") or trial["commits"] != trial["completed_frames"]
            for trial in phases.values()
        ):
            raise ValueError("missing SDK timings or frame completions")
        result["pipeline"] = pipeline_stats(serial_text, metadata["guest"]["dispatch_cpus"])
        result["unmeasured"].remove("kernel pointer queue occupancy")
    (folder / "baseline.json").write_text(json.dumps(result, indent=2) + "\n")
    return result


def reference_platform(folder, result, accel, cpus):
    metadata = result["metadata"]
    guest = metadata["guest"].copy()
    if f"accel={accel}" not in guest["machine"].split(","):
        raise ValueError(f"{folder}: accelerator did not match {accel}")
    counts = ("requested_vcpus", "emulator_vcpus", "kernel_online_cpus", "dispatch_cpus")
    if any(guest.get(field) != cpus for field in counts):
        raise ValueError(f"{folder}: incomplete or unexpected vCPU topology")
    outcome = metadata["result"]
    if not outcome["ok"] or outcome["missing"] or outcome["forbidden"]:
        raise ValueError(f"{folder}: failed marker budget")

    command = guest["qemu_command"].copy()
    # Per-boot capture paths differ. Preserve their transport and options.
    serial = command.index("-serial") + 1
    qmp = command.index("-qmp") + 1
    if command[serial].startswith("file:"):
        command[serial] = "file:<serial-log>"
    if command[qmp].startswith("unix:"):
        _, separator, options = command[qmp].partition(",")
        command[qmp] = "unix:<qmp-socket>" + separator + options
    guest["qemu_command"] = command
    return {
        "markers_sha256": digest(folder / "markers.json"),
        "git": {
            field: metadata["git"][field] for field in ("commit", "tracked_diff_sha256")
        },
        "image": metadata["image"],
        "tools": metadata["tools"],
        "guest": guest,
        "host": metadata["host"],
        "clock": metadata["clock"],
    }


def boot_spread(values):
    if any(
        type(value) not in (int, float) or not math.isfinite(value) or value < 0
        for value in values
    ):
        raise ValueError("invalid duration in baseline series")
    median = statistics.median(values)
    return {
        "median": median,
        "median_absolute_deviation": statistics.median(abs(value - median) for value in values),
        "min": min(values),
        "max": max(values),
        "per_boot": values,
    }


def summarize_boots(boots, accel, cpus):
    reference = None
    for folder, result in boots:
        identity = reference_platform(folder, result, accel, cpus)
        if reference is None:
            reference = identity
        elif identity != reference:
            changed = ", ".join(key for key in identity if identity[key] != reference[key])
            raise ValueError(f"{folder}: baseline reference changed ({changed})")
    results = [result for _, result in boots]
    return {
        "schema_version": 1,
        "reference": reference,
        "boot_reports": [str(Path(folder.name) / "baseline.json") for folder, _ in boots],
        "harness_start_to_ready_wall_ms": boot_spread([
            result["metadata"]["measurements"]["launch_to_ready_wall_ms"] for result in results
        ]),
        "ui_stream_ms": {
            scene: boot_spread([
                r["ui"][scene]["stream_completion_ms"]["p50"] for r in results
            ])
            for scene in UI_TRIALS
        },
        "wheel_burst_ms": boot_spread([r["ui"]["wheel-burst"]["wall_ms"] for r in results]),
        "core_elapsed_ms": {
            scene: boot_spread([r["core"][scene]["guest_elapsed_ms"]["p50"] for r in results])
            for scene in results[0]["core"]
        },
        "interpretation": (
            "Each observation represents a fresh guest boot. UI and core scenes use each "
            "boot's median excluding warmups, with one wheel burst per boot. Readiness "
            "runs from QEMU launch to observation of the ready marker. Host cache state and "
            "per-event and physical scanout latency are unmeasured."
        ),
    }


def run_boot(folder, args, reuse_image):
    folder.mkdir(parents=True, exist_ok=True)
    manifest = folder / "markers.json"
    manifest.write_text(json.dumps(contract(args.pipeline, args.batch_input), indent=2) + "\n")
    command = [
        sys.executable,
        str(ROOT / "tools/test_sdk_gui_fixture.py"),
        "latency",
        "--markers-file",
        str(manifest),
        "--run-dir",
        str(folder),
        "--accel",
        args.accel,
        "--cpus",
        str(args.cpus),
        "--timeout",
        "900",
        "--cmd-timeout",
        "600",
    ]
    if args.qmp_transport is not None:
        command.extend(["--qmp-transport", args.qmp_transport])
    if args.pin_vcpus:
        command += ["--pin-vcpus", args.pin_vcpus]
    if args.iso:
        command += ["--iso", str(args.iso.resolve())]
    elif reuse_image:
        command.append("--reuse-image")
    with (folder / "timing.log").open("w") as log:
        subprocess.run(command, cwd=ROOT, stdout=log, stderr=subprocess.STDOUT, check=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--accel", choices=("tcg", "kvm"), default="tcg")
    parser.add_argument("--cpus", type=int, default=1)
    parser.add_argument("--boots", type=int, default=1, help="number of fresh guest boots")
    parser.add_argument("--report-only", action="store_true")
    image = parser.add_mutually_exclusive_group()
    image.add_argument("--reuse-image", action="store_true")
    image.add_argument("--iso", type=Path, help="reuse an ISO containing this baseline fixture")
    parser.add_argument("--pin-vcpus", help="comma-separated host CPU IDs in guest order")
    parser.add_argument("--pipeline", action="store_true")
    parser.add_argument("--batch-input", action="store_true")
    parser.add_argument("--qmp-transport", choices=("unix", "stdio"))
    args = parser.parse_args()
    if args.boots < 1:
        parser.error("--boots must be at least 1")
    folder = args.output.resolve()
    if args.boots > 1:
        if not args.report_only and folder.exists() and any(folder.iterdir()):
            parser.error("a baseline series requires an empty --output directory")
        boots = []
        for boot in range(1, args.boots + 1):
            boot_folder = folder / f"boot-{boot:02d}"
            if not args.report_only:
                print(f"OP0 boot {boot}/{args.boots} in {boot_folder}", flush=True)
                run_boot(boot_folder, args, args.reuse_image or boot > 1)
            boots.append((boot_folder, report(boot_folder, strict=True)))
        result = summarize_boots(boots, args.accel, args.cpus)
        (folder / "series.json").write_text(json.dumps(result, indent=2) + "\n")
        print("saved", folder / "series.json")
        return
    if not args.report_only:
        run_boot(folder, args, args.reuse_image)
    result = report(folder)
    for scene, data in result["ui"].items():
        if "stream_completion_ms" in data:
            print(scene, data["stream_completion_ms"])
    print("saved", folder / "baseline.json")


if __name__ == "__main__":
    main()
