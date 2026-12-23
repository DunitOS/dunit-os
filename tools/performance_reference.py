#!/usr/bin/env python3
"""Run the OP0/OP9 reference scenes serially with the existing QEMU harness."""

import argparse
from dataclasses import dataclass, field
from datetime import datetime, timezone
from itertools import product
import json
import math
import os
from pathlib import Path
import re
import shutil
from statistics import median
import subprocess
import sys

from deadline_bench import APIC_MODES, DEADLINE_STDOUT, EXIT as DEADLINE_EXIT, STATUS_LINES
from deadline_bench import READY as DEADLINE_READY
from deadline_bench import load_json as load_deadline_json, manifest as deadline_manifest, verify as verify_deadline
from dunit_cli import ROOT
from dwm_cadence import NS_PER_MS, RESOLUTIONS, compare_drag_boots, drag_result, load_drag_json
from ipc_contention_bench import CASES, boot_name as ipc_boot_name, boot_result as ipc_boot_result, load_ipc_json
from performance_baseline import boot_spread
from performance_metadata import digest, read
from qemu_test import forbidden_marker_hits
from scheduler_gui_profile import EVENTS, PEER_READY, WARMUP, parse_evidence
from smp_scaling_bench import TOPOLOGIES, load_scaling_json
from smp_scaling_bench import summarize as summarize_cpu, verify as verify_cpu


SHARED_ISO = ROOT / "build/microkernel.iso"
BOOT_FILES = ("metadata.json", "qemu-serial.full.log", "qemu-stderr.log")
DEADLINE_SCENES = {f"deadline-{mode}": mode for mode in APIC_MODES}
DEADLINE_DONE = DEADLINE_STDOUT + "all waits delivered and workers joined"
CPU_TARGETS = {2: 1.5, 4: 2.5}
LATENCY_TARGETS = {"p95_ms": 33, "p99_ms": 50, "compositor_max_work_ms": 1000 / 60}
IMAGE_OPTIONS = ("terminal", "parked", "production", "dwm", "dwm_1440", "baseline", "loaded", "raster")
RASTER_FIXED_CHECKSUM = 3_693_560_208_944_190_779
RASTER_RECORD = re.compile(
    r"\[RASTER\] lanes=(\d+) trial=(\d+) frames=(\d+) sim_ns=(\d+) raster_ns=(\d+)"
    r" publish_ns=(\d+) frame_done_ns=(\d+) checksum=(\d+) submissions=(\d+)"
    r" worker_frames=(\d+)(?:\r?\n|$)"
)


@dataclass(frozen=True)
class Boot:
    path: Path
    cpus: int
    dispatch: int
    group: str
    pins: tuple[int, ...] = ()


@dataclass
class Scene:
    name: str
    folder: Path
    iso: Path | None = None
    profile: str = "full"
    markers: Path | None = None
    commands: list[list[str]] = field(default_factory=list)
    boots: list[Boot] = field(default_factory=list)
    reports: list[Path] = field(default_factory=list)

    def call(self, script, *args):
        self.commands.append([sys.executable, str(ROOT / "tools" / script), *map(str, args)])

    def boot(self, directory, cpus, dispatch=None, pins=(), group=None):
        self.boots.append(Boot(self.folder / directory, cpus, dispatch or cpus, group or directory, tuple(pins)))

    def report(self, *paths):
        self.reports.extend(self.folder / path for path in paths)


def cpu_list(cpus):
    return ",".join(map(str, cpus))


def iso_arg(path):
    return ("--iso", str(path)) if path else ()


def qemu_scene(scene, args, markers):
    scene.markers = ROOT / "tools" / markers
    scene.report("markers.json")
    scene.boot(".", args.vcpus, pins=args.pin_vcpus)
    scene.call(
        "qemu_test.py", *(iso_arg(scene.iso) or ("--build",)),
        "--markers-file", scene.folder / "markers.json", "--workdir", scene.folder,
        "--performance-record", scene.folder / "metadata.json", "--qmp-transport", "stdio",
        "--accel", args.accel, "--cpus", args.vcpus, "--pin-vcpus", cpu_list(args.pin_vcpus),
        "--idle-vcpu-seconds", 1, "--boot-timeout", 150, "--cmd-timeout", 100, "--timeout", 300,
    )


def deadline_cases(mode):
    for firmware, clock, cpus in product(("BIOS", "UEFI"), ("hpet", "pit"), (1, 4)):
        yield f"{firmware.lower()}-{clock}-{cpus}cpu-{mode}", firmware, clock, cpus


def make_plan(args):
    output = args.output
    scenes = {}

    def add(name, iso=None, profile="full"):
        row = Scene(name, output / name / "run", iso, profile)
        scenes[name] = row
        return row

    accel = ("--accel", args.accel)
    cpus = ("--cpus", args.vcpus)
    boots = ("--boots", args.boots)
    pins = ("--pin-vcpus", cpu_list(args.pin_vcpus))
    indices = range(1, args.boots + 1)
    terminal = args.terminal_iso or output / "images/cpu-dispatch.iso"
    terminal_scenes = {"deadline-xapic", "deadline-x2apic", "gpu-scanout",
                       "storage-ahci", "storage-virtio", "ipc-contention"}

    for mode, iso, sizes in (
        ("dispatch", args.terminal_iso, args.topologies),
        ("parked", args.parked_iso, (4,)),
        ("production", args.production_iso, (4,)),
    ):
        name = f"cpu-{mode}"
        row = add(name, iso)
        row.call("smp_scaling_bench.py", "--output", row.folder, *accel, *boots,
                 "--mode", mode, "--cpus", *sizes, "--host-cpus", *args.host_cpus,
                 *iso_arg(iso), *(("--clock", "pit") if mode == "production" else ()))
        row.report("results.json", "summary.json")
        for n, index in product(sizes, indices):
            row.boot(f"{n}cpu-{index:02d}", n, 1 if mode == "parked" else n,
                     args.host_cpus[:n], group=f"{n}cpu")

    if args.accel == "kvm":
        for name, mode in DEADLINE_SCENES.items():
            row = add(name, terminal)
            row.call("deadline_bench.py", "--output", row.folder, "--apic-mode", mode,
                     *iso_arg(terminal))
            row.report("results.json")
            for case, _, _, n in deadline_cases(mode):
                row.boot(case, n)

    row = add("baseline", args.baseline_iso)
    row.call("performance_baseline.py", "--output", row.folder, *accel, *cpus, *boots,
             "--qmp-transport", "stdio", "--pipeline", *pins, *iso_arg(row.iso))
    for index in indices:
        folder = f"boot-{index:02d}" if args.boots > 1 else "."
        row.boot(folder, args.vcpus, pins=args.pin_vcpus, group="input-and-fixed-work")
        row.report(f"{folder}/baseline.json")
    if args.boots > 1:
        row.report("series.json")

    for pixels, resolution, iso in (("1080", "1920x1080", args.dwm_iso),
                                    ("1440", "2560x1440", args.dwm_1440_iso)):
        row = add(f"dwm-{pixels}", iso, "dwm")
        row.call("dwm_cadence.py", "--output", row.folder, *accel, *cpus, *boots,
                 "--resolution", resolution, *pins, *iso_arg(iso),
                 *(("--apic-mode", args.dwm_apic_mode) if args.dwm_apic_mode else ()))
        for index in indices:
            folder = f"boot-{index:02d}"
            row.boot(folder, args.vcpus, pins=args.pin_vcpus, group="drag")
            row.report(f"{folder}/result.json", f"{folder}/before-drag.ppm", f"{folder}/after-drag.ppm")
        row.report("series.json")

    if args.accel == "kvm":
        row = add("desktop-loaded", args.loaded_iso, "dwm")
        for index in indices:
            order = ("off", "on") if index % 2 else ("on", "off")
            for profile in order:
                folder = f"boot-{index:02d}-{profile}"
                image = row.iso or (SHARED_ISO if row.commands else None)
                row.call("scheduler_gui_profile.py", "--output", row.folder / folder, *cpus,
                         *pins, "--profile", profile, "--qmp-transport", "stdio", *iso_arg(image),
                         *(("--clients", args.desktop_clients) if args.desktop_clients > 1 else ()))
                row.boot(folder, args.vcpus, pins=args.pin_vcpus, group=profile)
                row.report(f"{folder}/latency.json")

    row = add("raster", args.raster_iso, "dwm")
    row.markers = ROOT / "tools/sdk_raster_markers.json"
    row.report("markers.json")
    desktop_cpus = (*args.pin_vcpus, *(cpu for cpu in args.host_cpus if cpu not in args.pin_vcpus))
    for index, n in enumerate((4, 1)):
        folder = f"{n}cpu"
        raster_pins = desktop_cpus[:n]
        image = row.iso or (SHARED_ISO if index else None)
        row.call("test_sdk_gui_fixture.py", "raster", "--run-dir", row.folder / folder,
                 *accel, "--cpus", n, "--qmp-transport", "stdio", "--pin-vcpus", cpu_list(raster_pins),
                 "--markers-file", row.folder / "markers.json", *iso_arg(image))
        row.boot(folder, n, pins=raster_pins)

    row = add("gpu-scanout", terminal)
    qemu_scene(row, args, "gpu_scanout_markers.json")

    for bus in ("ahci", "virtio"):
        row = add(f"storage-{bus}", terminal)
        bus_arg = ("--bus", bus)
        row.call("dunitfs_bench.py", "--output", row.folder, *accel, *cpus, *bus_arg,
                 *iso_arg(terminal), "--profile")
        for phase in ("setup", "write", "read"):
            row.boot(phase, args.vcpus)
        row.report("results.json")
        disk = row.folder / "setup/dunit-scratch.img"
        row.call("dunitfs_bench.py", "--output", row.folder / "readahead", *accel, *cpus,
                 *bus_arg, *iso_arg(terminal), "--readahead-disk", disk,
                 *(("--trace-virtio-reads",) if bus == "virtio" else ()))
        row.call("vfs_load_bench.py", "--output", row.folder / "vfs", *accel, *cpus,
                 *bus_arg, *iso_arg(terminal), "--disk", disk, "--path-waiter")
        for phase in ("readahead", "vfs"):
            row.boot(phase, args.vcpus)
            row.report(f"{phase}/results.json")

    row = add("ipc-contention", terminal)
    row.call("ipc_contention_bench.py", "--output", row.folder, *accel, *iso_arg(terminal),
             "--profile", "both")
    row.report("results.json")
    for case, (_, _, _, n) in CASES.items():
        for profiled in (False, True):
            row.boot(ipc_boot_name(case, profiled), n)

    selected = tuple(args.scene or scenes)
    unknown = set(selected) - scenes.keys()
    if unknown:
        raise ValueError(f"scenes unavailable for {args.accel}: {', '.join(sorted(unknown))}")
    plan = [row for name, row in scenes.items() if name in selected]
    if not args.terminal_iso and "cpu-dispatch" not in selected and terminal_scenes.intersection(selected):
        # Build the same full terminal smoke image when its CPU workload was filtered out.
        row = add("terminal-image")
        qemu_scene(row, args, "waitset_markers.json")
        plan.insert(0, row)
    return plan


def parse_cpus(value):
    try:
        cpus = tuple(int(cpu) for cpu in value.split(","))
    except ValueError as error:
        raise argparse.ArgumentTypeError("provide comma-separated CPU IDs") from error
    if min(cpus) < 0 or len(cpus) != len(set(cpus)):
        raise argparse.ArgumentTypeError("provide distinct nonnegative CPU IDs")
    return cpus


def host_topology(cpus, root=Path("/sys/devices/system/cpu")):
    return {cpu: {name: read(root / f"cpu{cpu}/topology" / file) for name, file in (
        ("package", "physical_package_id"), ("core", "core_id"),
        ("siblings", "thread_siblings_list"),
    )} for cpu in cpus}


def load_json(path):
    return json.loads(path.read_text())


def check_boot(boot, metadata, args, expected_image):
    image = metadata["image"]
    if any(image[key] != expected_image[key] for key in ("sha256", "bytes", "profile")):
        raise ValueError(f"{boot.path}: ISO hash, size or profile changed")
    guest = metadata["guest"]
    expected = {"requested_vcpus": boot.cpus, "emulator_vcpus": boot.cpus,
                "kernel_online_cpus": boot.cpus, "dispatch_cpus": boot.dispatch}
    if (any(guest.get(key) != value for key, value in expected.items())
            or f"accel={args.accel}" not in guest["machine"].split(",")):
        raise ValueError(f"{boot.path}: accelerator or guest topology mismatch")
    if metadata["host"]["affinity"] != sorted(args.host_cpus):
        raise ValueError(f"{boot.path}: launcher CPU affinity changed")
    marker_result = metadata["result"]
    if marker_result["ok"] is not True or marker_result["missing"] or marker_result["forbidden"]:
        raise ValueError(f"{boot.path}: guest marker contract failed ({marker_result['reason']})")
    pins = guest.get("vcpu_host_cpus")
    if boot.pins and pins != list(boot.pins):
        raise ValueError(f"{boot.path}: vCPU affinity mismatch")
    if boot.pins and "idle_vcpus" in metadata["measurements"]:
        observed = [(row["index"], row["host_affinity"])
                    for row in metadata["measurements"]["idle_vcpus"]["vcpus"]]
        if observed != [(index, [cpu]) for index, cpu in enumerate(boot.pins)]:
            raise ValueError(f"{boot.path}: sampled vCPU affinity mismatch")


def percent(value):
    value = float(value)
    if not 0 <= value <= 100:
        raise argparse.ArgumentTypeError("provide a percentage in [0, 100]")
    return value


def raster_metrics(scene):
    results = {}
    for boot in scene.boots:
        serial = (boot.path / "qemu-serial.full.log").read_text()
        trials = [tuple(map(int, row)) for row in RASTER_RECORD.findall(serial)]
        if (len(trials) != serial.count("[RASTER] lanes=")
                or [(trial, lanes) for lanes, trial, *_ in trials] != list(product(range(6), (1, 2)))):
            raise ValueError(f"{boot.path}: missing or duplicate raster trials")
        timings = {1: [], 2: []}
        for lanes, trial, frames, sim, raster, publish, frame_done, checksum, submissions, worker_frames in trials:
            if frames != 16 or (trial and submissions != frames) or not 0 < frame_done <= publish:
                raise ValueError(f"{boot.path}: invalid raster workload or frame completion")
            if checksum != RASTER_FIXED_CHECKSUM:
                raise ValueError(f"{boot.path}: raster fixed scene checksum mismatch")
            if worker_frames != (frames if lanes == 2 else 0):
                raise ValueError(f"{boot.path}: missing or unexpected raster worker completions")
            if trial:
                timings[lanes].append((sim, raster, publish, frame_done))
        metrics = ("simulation_ns", "raster_ns", "publication_ns", "frame_done_ns")
        results[boot.group] = {}
        for lanes, values in timings.items():
            by_stage = {}
            for stage, samples in zip(metrics, zip(*values, strict=True), strict=True):
                spread = boot_spread(list(samples))
                spread["per_trial"] = spread.pop("per_boot")
                by_stage[stage] = spread
            results[boot.group][f"{lanes}lane"] = by_stage
    return {"checksum": RASTER_FIXED_CHECKSUM, "frames_per_trial": 16, "warmup_trials": 1,
            "worker_frames_per_trial": {"1lane": 0, "2lane": 16}, "timings": results}


def cpu_dispatch_metrics(scene, boots, accel):
    """Rebuild the CPU gate inputs from the same raw files as the live benchmark."""
    if not boots or len({boot.path for boot, _ in boots}) != len(boots):
        raise ValueError("missing or duplicate CPU dispatch boots")
    results = {}
    for boot, metadata in boots:
        serial = (boot.path / "qemu-serial.full.log").read_text()
        try:
            boot_result = verify_cpu(serial, metadata, boot.cpus, "dispatch", list(boot.pins), accel)
        except (ValueError, KeyError, TypeError) as error:
            raise ValueError(f"{boot.path}: invalid raw CPU evidence: {error}") from error
        results.setdefault(boot.cpus, []).append(boot_result)
    summary = summarize_cpu(results, accel, "dispatch")
    for name, replayed in (("results.json", results), ("summary.json", summary)):
        stored = load_scaling_json((scene.folder / name).read_text())
        replayed = {str(n): row for n, row in replayed.items()}
        # Compare JSON types too: Python considers True == 1 and 1.0 == 1.
        if json.dumps(stored, sort_keys=True) != json.dumps(replayed, sort_keys=True):
            raise ValueError(f"stored CPU {name} does not match replayed boot evidence")
    return {str(n): row for n, row in summary.items()}


def drag_metrics(scene):
    resolution = {"dwm-1080": RESOLUTIONS["1920x1080"], "dwm-1440": RESOLUTIONS["2560x1440"]}[scene.name]
    if not scene.boots or len({boot.path for boot in scene.boots}) != len(scene.boots):
        raise ValueError("missing or duplicate DWM drag boots")

    def require_match(path, replayed):
        stored = load_drag_json(path.read_text())
        # Compare JSON types too: Python considers True == 1 and 1.0 == 1.
        if (json.dumps(stored, sort_keys=True, allow_nan=False)
                != json.dumps(replayed, sort_keys=True, allow_nan=False)):
            raise ValueError(f"{path}: stored drag evidence does not match replay")

    replayed = []
    for boot in scene.boots:
        metadata = load_drag_json((boot.path / "metadata.json").read_text())
        # The integrated runner applies its budgets after replay, not in run_boot.
        result = drag_result(boot.path, resolution, metadata)
        result["verified_image_profile"] = "dwm"
        require_match(boot.path / "result.json", result)
        if replayed:
            compare_drag_boots(replayed[0], result)
        replayed.append(result)
    require_match(scene.folder / "series.json", replayed)
    drag = [row["drag"] for row in replayed]
    stats = {metric: boot_spread([row[metric] for row in drag])
             for metric in ("late_work_percent", "long_gap_percent")}
    work_p95 = []
    for row in drag:
        work = row["work"]
        upper = work["p95_upper_ms"]
        # In the overflow bucket the exact maximum is a conservative upper bound.
        work_p95.append(upper if upper is not None else (work["max_ns"] + NS_PER_MS - 1) // NS_PER_MS)
    stats["work_p95_upper_ms"] = boot_spread(work_p95)
    return stats


def ipc_contention_metrics(scene):
    cases = {ipc_boot_name(case, profiled): (case, profiled)
             for case in CASES for profiled in (False, True)}
    if ([boot.group for boot in scene.boots] != list(cases)
            or len({boot.path for boot in scene.boots}) != len(scene.boots)):
        raise ValueError("missing, extra or out-of-order IPC contention boots")
    replayed = {}
    for boot in scene.boots:
        case, profiled = cases[boot.group]
        serial = (boot.path / "qemu-serial.full.log").read_text()
        metadata = load_ipc_json((boot.path / "metadata.json").read_text())
        try:
            replayed[boot.group] = ipc_boot_result(serial, metadata, case, profiled)
        except (ValueError, KeyError, TypeError) as error:
            raise ValueError(f"{boot.path}: invalid raw IPC evidence: {error}") from error
    stored = load_ipc_json((scene.folder / "results.json").read_text())
    # Compare JSON types too: Python considers True == 1 and 1.0 == 1.
    if (json.dumps(stored, sort_keys=True, allow_nan=False)
            != json.dumps(replayed, sort_keys=True, allow_nan=False)):
        raise ValueError("stored IPC results.json does not match replayed boot evidence")
    return {name: {"mode": row["mode"], "bytes": row["bytes"], "clients": row["clients"],
                   "measured_trials": len(row["group_ns"]) - 1,
                   "median_group_ns": row["median_group_ns"]}
            for name, row in replayed.items()}


def replay_deadline_boot(serial, metadata, firmware, clock, cpus, mode):
    if type(metadata["guest"].get("requested_vcpus")) is not int:
        raise ValueError("requested_vcpus must be an integer")
    result = verify_deadline(serial, metadata, clock, cpus, mode)

    lines = serial.splitlines()
    trials = [i for i, line in enumerate(lines)
              if line.startswith(DEADLINE_STDOUT) and line not in STATUS_LINES]
    ready = [i for i, line in enumerate(lines)
             if line in (DEADLINE_READY, "root@dunit:~# " + DEADLINE_READY)]
    # The phase-scoped marker checks must cover the entire measured workload,
    # even if metadata claims the original marker contract passed.
    if len(ready) != 1 or serial.count(DEADLINE_READY) != 1 or ready[0] >= trials[0]:
        raise ValueError("expected one terminal readiness boundary before all deadline trials")

    suite = deadline_manifest(firmware, clock, cpus, mode)
    missing = [marker for marker in suite["required"] if marker not in serial]
    forbidden = forbidden_marker_hits(serial, suite["forbidden"])
    if missing or forbidden:
        raise ValueError(f"raw deadline marker contract failed (missing={missing}, forbidden={forbidden})")

    observed = metadata["clock"]  # verify_deadline already checked the exact clock values.
    for prefix, expected in (
        ("[BOOT] firmware=", firmware),
        ("[CLOCK] ", f"source={clock} resolution_ns={observed['guest_resolution_ns']} "
                     f"event={observed['guest_timer_event']}"),
        ("[CLOCK-SMP] ", f"bracketed_cpus={cpus}"),
    ):
        rows = [line for line in lines if line.startswith(prefix)]
        if rows != [prefix + expected]:
            raise ValueError(f"missing or contradictory exact {prefix.strip()} row")

    status = [(i, line) for i, line in enumerate(lines) if line in STATUS_LINES]
    # The matrix runs `deadlines`, not the separate `idle` command.
    if (len(status) != 1 or status[0][1] != DEADLINE_DONE
            or not trials[-1] < status[0][0] < lines.index(DEADLINE_EXIT)):
        raise ValueError("expected one deadline completion after all trials and before exit")
    return {"metadata": metadata, **result}


def deadline_metrics(scene, boots, mode):
    cases = list(deadline_cases(mode))
    expected = [(name, scene.folder / name, cpus, cpus) for name, _, _, cpus in cases]
    if [(boot.group, boot.path, boot.cpus, boot.dispatch) for boot, _ in boots] != expected:
        raise ValueError("missing, extra or out-of-order deadline boots")
    stored = load_deadline_json((scene.folder / "results.json").read_text())
    if not isinstance(stored, dict) or list(stored) != [case[0] for case in cases]:
        raise ValueError("missing, extra or out-of-order stored deadline cases")

    metrics = {}
    for (name, firmware, clock, cpus), (boot, metadata) in zip(cases, boots, strict=True):
        serial = (boot.path / "qemu-serial.full.log").read_text()
        try:
            replayed = replay_deadline_boot(serial, metadata, firmware, clock, cpus, mode)
            # JSON comparison preserves the types that Python treats as equal (1, True, 1.0).
            if (json.dumps(stored[name], sort_keys=True, allow_nan=False)
                    != json.dumps(replayed, sort_keys=True, allow_nan=False)):
                raise ValueError("stored deadline result does not match replayed boot evidence")
        except (ValueError, KeyError, TypeError) as error:
            raise ValueError(f"{boot.path}: invalid raw deadline evidence: {error}") from error

        trials = replayed["trials"]
        metrics[name] = {
            "apic_mode": replayed["apic_mode"],
            "waits_delivered": sum(len(row["overshoot_ns"]) for row in trials),
            "idle": {"pit": trials[0]["pit"], "lapic": trials[0]["lapic"]},
        }
        stages = metrics[name]["scenes"] = {}
        for stage in ("quiet", "loaded"):
            rows = [row for row in trials if row["scene"] == stage and row["trial"] > 0]
            samples = sorted(ns for row in rows for ns in row["overshoot_ns"])
            stages[stage] = {
                "trials": len(rows), "samples": len(samples),
                "p95_ns": samples[(95 * len(samples) + 99) // 100 - 1], "max_ns": samples[-1],
                "pit": sum(row["pit"] for row in rows),
                "lapic": [sum(column) for column in zip(*(row["lapic"] for row in rows), strict=True)],
            }
    return metrics


def scene_metrics(scene, *, desktop_clients=1):
    if scene.name in ("dwm-1080", "dwm-1440"):
        return drag_metrics(scene)
    if scene.name == "raster":
        return raster_metrics(scene)
    if scene.name == "ipc-contention":
        return ipc_contention_metrics(scene)
    if scene.name != "desktop-loaded":
        return None
    if desktop_clients not in (1, 2):
        raise ValueError("loaded desktop requires one or two planned publishing clients")
    profiles = {"off": [], "on": []}
    verified_peer_boots = 0
    for boot in scene.boots:
        row = load_json(boot.path / "latency.json")
        samples = row["samples_ns"]
        profiled = boot.group == "on"
        if (row["profiled"] is not profiled or len(samples) != EVENTS - WARMUP
                or row["samples"] != len(samples) or any(type(ns) is not int or ns <= 0 for ns in samples)):
            raise ValueError(f"{boot.path}: missing or invalid scheduler latency samples")
        work = row["compositor_max_work_ns"]
        if (profiled and (type(work) is not int or work <= 0)) or (not profiled and work is not None):
            raise ValueError(f"{boot.path}: missing or unexpected profiled compositor work")
        serial = (boot.path / "qemu-serial.full.log").read_text()
        replayed = parse_evidence((boot.path / "run.log").read_text(), serial,
                                  profiled=profiled, clients=desktop_clients)
        if samples != replayed["samples_ns"]:
            raise ValueError(f"{boot.path}: stored input timing does not match raw measurements")
        if work != replayed["compositor_max_work_ns"]:
            raise ValueError(f"{boot.path}: stored compositor work does not match guest counters")
        if desktop_clients == 2:
            if row.get("peer") != replayed["peer"]:
                raise ValueError(f"{boot.path}: stored peer progress does not match guest acknowledgements")
            verified_peer_boots += 1
        elif row.get("peer") is not None or PEER_READY in serial:
            raise ValueError(f"{boot.path}: unexpected second publishing client")
        row["p95_ms"] = sorted(samples)[(95 * len(samples) + 99) // 100 - 1] / 1e6
        profiles[boot.group].append(row)
    if not profiles["off"] or len(profiles["off"]) != len(profiles["on"]):
        raise ValueError("missing or unpaired loaded desktop boots")
    summaries = {}
    for profile, rows in profiles.items():
        samples = sorted(ns for row in rows for ns in row["samples_ns"])
        n = len(samples)
        summaries[profile] = {
            "samples": n,
            "p50_ms": median(samples) / 1e6,
            "p95_ms": samples[(95 * n + 99) // 100 - 1] / 1e6,
            "p99_ms": samples[(99 * n + 99) // 100 - 1] / 1e6,
            "max_ms": samples[-1] / 1e6,
            "p95_ms_between_boots": boot_spread([row["p95_ms"] for row in rows]),
        }
    work = boot_spread([row["compositor_max_work_ns"] / 1e6 for row in profiles["on"]])
    summaries["on"]["compositor_max_work_ms"] = work["max"]
    deltas = [on["p95_ms"] - off["p95_ms"] for off, on in zip(profiles["off"], profiles["on"], strict=True)]
    return {"profiles": summaries, "tail_percentile_method": "nearest rank over events from fresh boots",
            "publishing_clients": desktop_clients, "verified_peer_boots": verified_peer_boots,
            "work_ms_between_profiled_boots": work,
            "profile_on_minus_off_p95_ms": {"per_pair": deltas, "median": median(deltas)}}


def gates(scene, args, topology, metrics):
    checks = []
    if scene.name == "cpu-dispatch" and args.accel == "kvm":
        physical = [topology[cpu]["siblings"] for cpu in args.host_cpus[:max(CPU_TARGETS)]]
        if (tuple(sorted(args.topologies)) != TOPOLOGIES or not all(physical)
                or len(set(physical)) != len(physical)):
            return {"status": "unavailable", "reason": "requires 1/2/4/8 vCPUs and four distinct host cores"}
        for n, target in CPU_TARGETS.items():
            speedup = metrics[str(n)]["speedup"]
            if type(speedup) not in (int, float) or not math.isfinite(speedup) or speedup <= 0:
                raise ValueError(f"invalid fixed-work speedup at {n} vCPUs")
            checks.append({"vcpus": n, "minimum_speedup": target, "speedup": speedup,
                           "ok": speedup >= target})
    elif scene.name == "desktop-loaded":
        if args.accel != "kvm" or args.vcpus != 4:
            return {"status": "unavailable", "reason": "requires the four-vCPU KVM reference"}
        if (args.desktop_clients != 2 or metrics["publishing_clients"] != 2
                or not scene.boots or metrics["verified_peer_boots"] != len(scene.boots)):
            return {"status": "unavailable", "reason": "requires two verified publishing clients in every boot"}
        for profile in ("off", "on"):
            for metric, target in LATENCY_TARGETS.items():
                if profile == "off" and metric == "compositor_max_work_ms":
                    continue
                value = metrics["profiles"][profile][metric]
                if type(value) not in (int, float) or not math.isfinite(value) or value <= 0:
                    raise ValueError(f"invalid loaded desktop {profile} {metric}")
                checks.append({"profile": profile, "metric": metric, "maximum": target,
                               "value": value, "ok": value <= target})
    elif scene.name.startswith("dwm-"):
        limits = {"late_work_percent": args.max_late_work_percent,
                  "long_gap_percent": args.max_long_gap_percent,
                  "work_p95_upper_ms": args.max_work_p95_ms}
        for metric, target in limits.items():
            if target is not None:
                value = metrics[metric]["max"]
                checks.append({"metric": metric, "maximum": target, "value": value, "ok": value <= target})
        required = {
            "dwm-1080": {"late_work_percent": "--max-late-work-percent", "long_gap_percent": "--max-long-gap-percent"},
            "dwm-1440": {"work_p95_upper_ms": "--max-work-p95-ms", "long_gap_percent": "--max-long-gap-percent"},
        }.get(scene.name, {})
        missing = [option for metric, option in required.items() if limits[metric] is None]
        if args.accel == "kvm" and missing and all(check["ok"] for check in checks):
            return {"status": "unavailable", "reason": "missing calibrated KVM drag limits: " + ", ".join(missing),
                    "checks": checks}
    if checks:
        return {"status": "pass" if all(check["ok"] for check in checks) else "fail", "checks": checks}
    return None


def artifact(path, output):
    return {"path": str(path.relative_to(output)), "bytes": path.stat().st_size, "sha256": digest(path)}


def verify_scene(scene, args, topology, identity, pinned):
    image = scene.iso or SHARED_ISO
    observed = {"sha256": digest(image), "bytes": image.stat().st_size, "profile": scene.profile}
    if scene.iso and any(observed[key] != pinned[scene.iso][key] for key in ("sha256", "bytes")):
        raise ValueError(f"{scene.name}: pinned ISO changed during the scene")
    boots = []
    replay_boots = []
    deadline_mode = DEADLINE_SCENES.get(scene.name)
    for boot in scene.boots:
        for name in BOOT_FILES:
            if not (boot.path / name).is_file():
                raise ValueError(f"missing {boot.path / name}")
        raw = boot.path / "metadata.json"
        if scene.name == "cpu-dispatch":
            metadata = load_scaling_json(raw.read_text())
        elif deadline_mode:
            metadata = load_deadline_json(raw.read_text())
        else:
            metadata = load_json(raw)
        check_boot(boot, metadata, args, observed)
        if scene.name == "cpu-dispatch" or deadline_mode:
            replay_boots.append((boot, metadata))
        reference = {"git": metadata["git"], "host": metadata["host"], "qemu": metadata["tools"]["qemu"]}
        if identity and identity != reference:
            raise ValueError(f"{raw}: source, host or QEMU changed during the reference run")
        identity = reference
        boots.append({"metadata": str(raw.relative_to(args.output)), "group": boot.group, "guest": metadata["guest"],
                      "clock": metadata["clock"], "result": metadata["result"],
                      "launch_to_ready_wall_ms": metadata["measurements"]["launch_to_ready_wall_ms"]})
    for report in scene.reports:
        if not report.is_file() or not report.stat().st_size:
            raise ValueError(f"missing or empty {report}")
        if report.suffix == ".json" and scene.name != "cpu-dispatch" and not deadline_mode:
            load_json(report)
    retained = image
    if scene.iso is None:
        name = "cpu-dispatch" if scene.name == "terminal-image" else scene.name
        retained = args.output / "images" / f"{name}.iso"
        retained.parent.mkdir(exist_ok=True)
        shutil.copyfile(image, retained)
        if digest(retained) != observed["sha256"]:
            raise ValueError(f"{scene.name}: ISO changed while copying to {retained}")
        pinned[retained] = observed
    groups = {}
    for boot in boots:
        groups.setdefault(boot["group"], []).append(boot["launch_to_ready_wall_ms"])
    if scene.name == "cpu-dispatch":
        metrics = cpu_dispatch_metrics(scene, replay_boots, args.accel)
    elif deadline_mode:
        metrics = deadline_metrics(scene, replay_boots, deadline_mode)
    else:
        metrics = scene_metrics(scene, desktop_clients=args.desktop_clients)
    return {
        "image": {"source_path": str(image), "path": str(retained.relative_to(args.output)),
                  **observed},
        "boots": boots,
        "boot_ready_ms": {key: boot_spread(values) for key, values in groups.items()},
        "metrics": metrics,
        "numeric_gates": gates(scene, args, topology, metrics),
    }, identity


def write_manifest(path, manifest):
    pending = path.with_suffix(".tmp")
    pending.write_text(json.dumps(manifest, indent=2, allow_nan=False) + "\n")
    pending.replace(path)


def timestamp():
    return datetime.now(timezone.utc).isoformat()


def image_inputs(args):
    copies = {}
    for name in IMAGE_OPTIONS:
        option = f"{name}_iso"
        path = getattr(args, option)
        if path is not None:
            source = path.resolve()
            copy = copies.setdefault(source, args.output / "images" / f"input-{name}.iso")
            setattr(args, option, copy)
    return {copy: source for source, copy in copies.items()}


def pin_inputs(plan, inputs, output):
    pinned, evidence = {}, []
    needed = {scene.iso for scene in plan}
    for image, source in inputs.items():
        if image not in needed:
            continue
        row = {"source_path": str(source), "path": str(image.relative_to(output))}
        evidence.append(row)
        try:
            image.parent.mkdir(exist_ok=True)
            shutil.copyfile(source, image)
            info = artifact(image, output)
            if info["sha256"] != digest(source):
                raise ValueError(f"ISO changed while copying {source}")
            pinned[image] = info
            row.update(info)
        except (OSError, ValueError) as error:
            row["error"] = str(error)
    return pinned, evidence


def run(plan, inputs, args, topology):
    manifest_path = args.output / "reference.json"
    manifest = {"schema_version": 1, "started_utc": timestamp(), "status": "running",
                "accelerator": args.accel, "host_cpus": list(args.host_cpus),
                "desktop_clients": args.desktop_clients,
                "host_topology": topology, "plan": [scene.name for scene in plan], "scenes": []}
    with manifest_path.open("x") as file:
        json.dump(manifest, file, indent=2)
    pinned, manifest["input_images"] = pin_inputs(plan, inputs, args.output)
    write_manifest(manifest_path, manifest)
    identity = None
    for scene in plan:
        print(f"[PERFORMANCE-REFERENCE] {scene.name}", flush=True)
        launcher = ["taskset", "-c", cpu_list(args.host_cpus)]
        commands = [launcher + command for command in scene.commands]
        row = {"name": scene.name, "status": "running", "argv": commands, "started_utc": timestamp()}
        manifest["scenes"].append(row)
        write_manifest(manifest_path, manifest)
        row_dir = scene.folder.parent
        row_dir.mkdir()
        try:
            if scene.iso and scene.iso not in pinned:
                raise ValueError(f"required ISO snapshot is unavailable: {scene.iso}")
            if scene.markers:
                scene.folder.mkdir()
                shutil.copyfile(scene.markers, scene.folder / "markers.json")
            logs = row.setdefault("commands", [])
            for index, argv in enumerate(commands, 1):
                log_path = row_dir / f"command-{index:02d}.log"
                with log_path.open("wb") as log:
                    status = subprocess.run(argv, cwd=ROOT, stdout=log, stderr=subprocess.STDOUT).returncode
                logs.append({"log": str(log_path.relative_to(args.output)), "status": status})
                if status:
                    raise ValueError(f"wrapper exited {status}; see {log_path}")
            evidence, identity = verify_scene(scene, args, topology, identity, pinned)
            manifest["reference"] = identity
            row.update(evidence, status="pass")
            gate = evidence["numeric_gates"]
            if gate is not None:
                if gate["status"] == "fail":
                    raise ValueError("numeric budget exceeded")
                if gate["status"] == "unavailable":
                    row["status"] = "incomplete"
                    print(f"  numerical budget unavailable: {gate['reason']}", file=sys.stderr, flush=True)
        except (OSError, ValueError, KeyError, TypeError) as error:
            row.update(status="fail", error=str(error))
            print(f"  {error}", file=sys.stderr, flush=True)
        except KeyboardInterrupt:
            row.update(status="interrupted")
            manifest["status"] = "interrupted"
            raise
        finally:
            row["finished_utc"] = timestamp()
            row["artifacts"] = [artifact(path, args.output) for path in sorted(row_dir.rglob("*"))
                                if path.is_file() and not path.is_symlink()]
            write_manifest(manifest_path, manifest)
    statuses = {row["status"] for row in manifest["scenes"]}
    status = "fail" if "fail" in statuses else "incomplete" if "incomplete" in statuses else "pass"
    manifest.update(status=status, finished_utc=timestamp())
    write_manifest(manifest_path, manifest)
    print(f"[PERFORMANCE-REFERENCE] {status}: {manifest_path}", flush=True)
    return {"pass": 0, "fail": 1, "incomplete": 2}[status]


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--accel", choices=("kvm", "tcg"), default="kvm")
    parser.add_argument("--host-cpus", required=True, type=parse_cpus, help="ordered Linux CPU IDs, comma-separated")
    parser.add_argument("--pin-vcpus", type=parse_cpus, help="ordered desktop vCPU pins; defaults to the first --vcpus host IDs")
    parser.add_argument("--vcpus", type=int, choices=(2, 4, 8), default=4)
    parser.add_argument("--desktop-clients", type=int, choices=(1, 2), default=1,
                        help="number of publishing clients; the loaded desktop budget requires two")
    parser.add_argument("--topologies", type=int, nargs="+", choices=TOPOLOGIES, default=TOPOLOGIES)
    parser.add_argument("--boots", type=int, choices=range(1, 21), default=5, metavar="1-20")
    parser.add_argument("--scene", action="append", help="select a scene by name; repeat to select several")
    parser.add_argument("--terminal-iso", type=Path, help="full terminal smoke ISO for CPU dispatch, storage, IPC, deadlines and GPU")
    parser.add_argument("--parked-iso", type=Path, help="full terminal smoke ISO with smp=off")
    parser.add_argument("--production-iso", type=Path, help="full terminal production ISO")
    parser.add_argument("--dwm-iso", type=Path, help="1080p DWM cadence fixture ISO")
    parser.add_argument("--dwm-1440-iso", type=Path, help="1440p DWM cadence fixture ISO")
    parser.add_argument("--baseline-iso", type=Path, help="full OP0 baseline ISO with pipeline diagnostics")
    parser.add_argument("--loaded-iso", type=Path, help="DWM scheduler latency ISO with both profiling configs")
    parser.add_argument("--raster-iso", type=Path, help="DWM raster fixture ISO")
    parser.add_argument("--dwm-apic-mode", choices=("xapic",), help="force xAPIC in the KVM DWM cadence scenes")
    parser.add_argument("--max-late-work-percent", type=percent, help="maximum late work share in each selected DWM cadence boot")
    parser.add_argument("--max-long-gap-percent", type=percent, help="maximum long frame gap share in each selected DWM cadence boot")
    parser.add_argument("--max-work-p95-ms", type=float, help="maximum work p95 upper bound for each selected DWM cadence boot")
    parser.add_argument("--plan", action="store_true", help="print the resolved commands and boot counts without running them")
    args = parser.parse_args(argv)
    args.output = args.output.resolve()
    if args.max_work_p95_ms is not None and not 0 < args.max_work_p95_ms < math.inf:
        parser.error("--max-work-p95-ms requires a positive finite duration")
    inputs = image_inputs(args)
    if len(set(args.topologies)) != len(args.topologies):
        parser.error("--topologies must be distinct")
    if args.pin_vcpus and (len(args.pin_vcpus) != args.vcpus or not set(args.pin_vcpus).issubset(args.host_cpus)):
        parser.error("provide one distinct --host-cpus member per desktop vCPU")
    args.pin_vcpus = args.pin_vcpus or args.host_cpus[:args.vcpus]
    if args.dwm_apic_mode and args.accel != "kvm":
        parser.error("--dwm-apic-mode requires --accel kvm")
    if args.desktop_clients > 1 and args.accel != "kvm":
        parser.error("--desktop-clients 2 requires the KVM loaded desktop scene")
    try:
        plan = make_plan(args)
    except ValueError as error:
        parser.error(str(error))
    if len(args.host_cpus) < max(boot.cpus for scene in plan for boot in scene.boots):
        parser.error("provide at least one distinct host CPU per selected guest vCPU")
    if args.plan:
        launch = ["taskset", "-c", cpu_list(args.host_cpus)]
        print(json.dumps([{"name": scene.name, "cold_boots": len(scene.boots),
                           "input_iso": str(inputs[scene.iso]) if scene.iso in inputs else None,
                           "argv": [launch + command for command in scene.commands]} for scene in plan], indent=2))
        return 0
    if not hasattr(os, "sched_getaffinity") or not set(args.host_cpus).issubset(os.sched_getaffinity(0)):
        parser.error("all --host-cpus must be available in the current Linux CPU affinity")
    if args.accel == "kvm" and not os.access("/dev/kvm", os.R_OK | os.W_OK):
        parser.error("KVM requires read and write access to /dev/kvm")
    if args.output.is_relative_to(ROOT) and subprocess.run(
        ["git", "check-ignore", "--quiet", "--", str(args.output)], cwd=ROOT
    ).returncode:
        parser.error("use an ignored output directory (such as build/performance/reference) or a path outside the repository")
    args.output.mkdir(parents=True, exist_ok=True)
    if any(args.output.iterdir()):
        parser.error("use a fresh output directory")
    try:
        return run(plan, inputs, args, host_topology(args.host_cpus))
    except KeyboardInterrupt:
        return 130


if __name__ == "__main__":
    raise SystemExit(main())
