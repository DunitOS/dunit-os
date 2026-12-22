#!/usr/bin/env python3
"""Measure idle and sustained window-drag publication in the native desktop."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tomllib

from check_image_profile import check_iso
from deadline_bench import APIC_MODES
from qemu_test import forbidden_marker_hits
from test_dwm_window_actions import ROOT, actions

BINS = 65
NS_PER_MS = 1_000_000
WINDOW_FRAMES = 128
RESOLUTIONS = {"1920x1080": (1920, 1080), "2560x1440": (2560, 1440)}
PIXEL_REGION = (90, 180, 750, 500)
DRAG_PATCH = (106, 150, 166, 190)
DRAG_OFFSET_X = 288
IDLE_WARMUP_SECONDS = 5
REFERENCE_FRAME_INTERVAL_MS = 16


def contract(folder, resolution):
    markers = json.loads((ROOT / "tools/dwm_release_markers.json").read_text())
    markers["description"] = "Measure settled idle and drag with Calculator, Files and Terminal open."
    markers["required"] += ["[DISPLAY] backend: bochs-vbe", "[PERF-CADENCE] seq=1 frames=128",
                            "gui_calc: surface presented OK", "[GUI-PRESENT] app=gui_files",
                            "[GUI-PRESENT] app=gui_terminal"]
    if resolution != RESOLUTIONS["1920x1080"]:
        width, height = resolution
        markers["required"] += [f"[DISPLAY] bochs set_mode {width}x{height}",
                                f"gui_server: [display] resolution set to {width}x{height}"]
    markers["run"] = {"actions": actions(folder, "cadence", resolution=resolution)}
    return markers


def verify_drag(folder, resolution):
    # Compare an interior Calculator patch. It includes controls and avoids
    # both the software cursor at the title bar and the window shadow.
    def image(file):
        raw = file.read_bytes()
        header = re.match(rb"P6\s+(\d+)\s+(\d+)\s+255\s", raw)
        if not header or tuple(map(int, header.groups())) != resolution:
            raise ValueError(f"{file}: expected {resolution[0]}x{resolution[1]} QEMU capture")
        width, height = resolution
        pixels = memoryview(raw)[header.end():]
        if len(pixels) != 3 * width * height:
            raise ValueError(f"{file}: truncated capture")
        return pixels

    def patch(pixels, left, top, right, bottom):
        width, _ = resolution
        return b"".join(pixels[(row * width + left) * 3:(row * width + right) * 3]
                        for row in range(top, bottom))

    captures = {name: image(folder / f"{name}.ppm") for name in ("before-drag", "after-drag")}
    left, top, right, bottom = DRAG_PATCH
    destination = (left + DRAG_OFFSET_X, top, right + DRAG_OFFSET_X, bottom)
    before = patch(captures["before-drag"], *DRAG_PATCH)
    before_destination = patch(captures["before-drag"], *destination)
    after = patch(captures["after-drag"], *destination)
    old = patch(captures["after-drag"], *DRAG_PATCH)
    if (len({before[p:p + 3] for p in range(0, len(before), 3)}) < 4 or after != before
            or old == before or before_destination == after):
        raise ValueError(f"{folder}: Calculator pixels did not move by the expected {DRAG_OFFSET_X} pixels")
    return {
        "calculator_patch_sha256": hashlib.sha256(before).hexdigest(),
        "pixel_comparison_xyxy": PIXEL_REGION,
        "pixel_patches_sha256": {
            name: hashlib.sha256(patch(pixels, *PIXEL_REGION)).hexdigest()
            for name, pixels in captures.items()
        },
    }


def hist_percentile(hist, percentile):
    samples = sum(hist)
    if not samples:
        return None
    rank = (percentile * samples + 99) // 100
    for index, count in enumerate(hist):
        rank -= count
        if rank <= 0:
            # Index 64 is overflow: the exact upper bound comes from max_ns.
            return index if index < BINS - 1 else None


def summarize_windows(windows):
    bins = {name: [sum(buckets) for buckets in zip(*(w[name] for w in windows), strict=True)]
            for name in ("work_bins", "gap_bins")}
    result = {name: sum(w[name] for w in windows)
              for name in ("frames", "presented", "work_late", "gaps_over_two_periods")}
    result["windows"] = [w["seq"] for w in windows]
    for key in ("work", "gap"):
        hist = bins[f"{key}_bins"]
        result[key] = {"histogram_ms": hist, "samples": sum(hist),
                       "max_ns": max(w[f"{key}_max_ns"] for w in windows)}
        for percentile in (50, 95, 99):
            result[key][f"p{percentile}_upper_ms"] = hist_percentile(hist, percentile)
    return result


def histogram_matches_max(bins, maximum):
    """Match the guest's ceil-millisecond buckets with saturating overflow."""
    if (len(bins) != BINS or type(maximum) is not int or not 0 <= maximum < 1 << 64
            or any(type(count) is not int or count < 0 for count in bins)):
        return False
    last = max((index for index, count in enumerate(bins) if count), default=None)
    if last is None:
        return maximum == 0
    expected = min((maximum + NS_PER_MS - 1) // NS_PER_MS, BINS - 1)
    return last == expected


def read_windows(serial):
    def fields(marker):
        records = {}
        for line in re.findall(rf"\[{marker}\] ([^\r\n]+)\r?\n", serial):
            row = {}
            for item in line.split():
                name, separator, value = item.partition("=")
                if not separator or not name or not value or name in row:
                    raise ValueError(f"{marker}: invalid or duplicate field {name!r}")
                row[name] = value
            sequence = int(row.pop("seq"))
            if sequence != len(records):
                raise ValueError(f"{marker}: invalid report sequence {sequence}")
            records[sequence] = row
        return records

    server = fields("PERF-SERVER")
    cadence = fields("PERF-CADENCE")
    # QEMU can quit before the final pair is fully written. Complete windows
    # must have both records.
    incomplete = set(server) - set(cadence)
    if incomplete not in (set(), {len(cadence)}) or set(cadence) - set(server):
        raise ValueError("performance reports do not pair by sequence")
    windows = []
    for seq, row in cadence.items():
        s = {name: int(value) for name, value in server[seq].items()}
        work = [int(item) for item in row.pop("work_bins").split(",")]
        gaps = [int(item) for item in row.pop("gap_bins").split(",")]
        w = {name: int(value) for name, value in row.items()}
        if not (histogram_matches_max(work, w["work_max_ns"])
                and histogram_matches_max(gaps, w["gap_max_ns"])):
            raise ValueError(f"cadence window {seq}: histogram does not match its exact maximum")
        if (w["frames"] != s["frames"] or w["frames"] not in range(1, WINDOW_FRAMES + 1)
                or sum(work) != w["frames"] or not 0 <= w["presented"] <= w["frames"]
                or sum(gaps) > max(0, w["presented"] - 1)
                or not 0 <= w["work_late"] <= sum(work)
                or not 0 <= w["gaps_over_two_periods"] <= sum(gaps)
                or min(s.values()) < 0 or s["clock_failures"] or s["lost"] > int(seq == 0)):
            raise ValueError(f"bad cadence window {seq}")
        windows.append({**w, "seq": seq, "work_bins": work, "gap_bins": gaps,
                        "pointer": s["pointer"], "lost": s["lost"],
                        "present_pixels": s["present_pixels"], "server": s})
    return windows


def check_reference_counters(win):
    """The fixed-period drag fixture has strict thresholds at whole milliseconds."""
    period = REFERENCE_FRAME_INTERVAL_MS
    # The producer rounds each duration up into one-ms bins, with overflow at 64.
    # Both cuts (16 and 32) are below overflow, so this is exact, not an estimate.
    if (win["work_late"] != sum(win["work_bins"][period + 1:])
            or win["gaps_over_two_periods"] != sum(win["gap_bins"][2 * period + 1:])):
        raise ValueError(f"cadence window {win['seq']}: late counters disagree with fixed-period histograms")


def parse_windows(serial):
    windows = read_windows(serial)
    for win in windows:
        check_reference_counters(win)
    if len(windows) < 3:
        raise ValueError("missing idle or drag profile windows")
    idle = windows[1]
    if idle["pointer"] or idle["presented"] >= WINDOW_FRAMES // 4 or idle["frames"] != WINDOW_FRAMES:
        raise ValueError("the second window was not settled and idle")
    # Require sustained pointer activity and publication. This excludes the
    # quiet intervals between launch, pointer positioning and screenshots.
    active = [w for w in windows[2:] if w["frames"] == WINDOW_FRAMES
              and w["pointer"] >= WINDOW_FRAMES and sum(w["gap_bins"]) >= WINDOW_FRAMES // 2]
    if not active:
        raise ValueError("no continuously presenting drag window")
    return windows, summarize_windows([idle]), summarize_windows(active)


def run_boot(folder, iso, overlay, args):
    folder.mkdir()
    manifest = folder / "markers.json"
    manifest.write_text(json.dumps(contract(folder, args.resolution), indent=2) + "\n")
    source = ["--iso", str(iso)] if iso else ["--build", "--config", "limine_dwm.conf",
                                              "--initrd-overlay", str(overlay)]
    command = [sys.executable, str(ROOT / "tools/qemu_test.py"), *source,
               "--markers-file", str(manifest), "--workdir", str(folder),
               "--performance-record", str(folder / "metadata.json"), "--qmp-transport", "stdio",
               "--ready-marker", "gui_server: desktop ready", "--image-profile", "dwm", "--accel", args.accel,
               "--cpus", str(args.cpus), "--timeout", "150", "--post-boot-delay",
               str(IDLE_WARMUP_SECONDS if args.pin_vcpus else 0)]
    if args.pin_vcpus:
        command += ["--pin-vcpus", ",".join(map(str, args.pin_vcpus)), "--idle-vcpu-seconds", "2"]
    if args.apic_mode == "xapic":
        command += ["--qemu-arg=-cpu", "--qemu-arg=host,x2apic=off"]
    with (folder / "run.log").open("w") as log:
        subprocess.run(command, cwd=ROOT, stdout=log, stderr=subprocess.STDOUT, check=True)
    metadata = load_drag_json((folder / "metadata.json").read_text())
    guest = metadata["guest"]
    if (guest["machine"] != f"q35,accel={args.accel}"
            or any(guest[key] != args.cpus for key in (
                "requested_vcpus", "emulator_vcpus", "kernel_online_cpus", "dispatch_cpus"))):
        raise ValueError(f"{folder}: unexpected VM topology")
    if args.apic_mode and guest.get("apic_mode") != APIC_MODES[args.apic_mode]:
        raise ValueError(f"{folder}: unexpected guest APIC mode")
    if args.pin_vcpus:
        idle_vcpus = metadata["measurements"]["idle_vcpus"]["vcpus"]
        expected = [(index, [cpu]) for index, cpu in enumerate(args.pin_vcpus)]
        if (guest.get("vcpu_host_cpus") != args.pin_vcpus
                or [(row["index"], row["host_affinity"]) for row in idle_vcpus] != expected):
            raise ValueError(f"{folder}: unexpected vCPU affinity")
    return drag_result(folder, args.resolution, metadata,
                       late_work=args.max_late_work_percent, long_gap=args.max_long_gap_percent)


def load_drag_json(text):
    def unique_keys(items):
        data = dict(items)
        if len(data) != len(items):
            raise ValueError("duplicate key in drag evidence")
        return data

    def reject_constant(token):
        raise ValueError(f"nonfinite number in drag evidence: {token}")

    return json.loads(text, object_pairs_hook=unique_keys, parse_constant=reject_constant)


def minimum_drag_input_ns(steps):
    start = steps.index({"measure_start": "window-drag"}) + 1
    stop = steps.index({"measure_end": "window-drag"}, start)
    if start == stop:
        raise ValueError("drag phase has no scheduled input")
    moves = (step["relative_motion"] for step in steps[start:stop])
    # The harness sleeps after each motion, including the last. A clipped
    # sleep at the command deadline cannot reach a successful measure_end.
    return sum(move["repeat"] * round(move["interval"] * 1_000_000_000) for move in moves)


def drag_result(folder, resolution, metadata, *, late_work=None, long_gap=None):
    """Replay the existing fixed-period drag oracle against one boot's raw files."""
    serial = (folder / "qemu-serial.full.log").read_text()
    suite = contract(folder, resolution)
    missing = [marker for marker in suite["required"] if marker not in serial]
    forbidden = forbidden_marker_hits(serial, suite["forbidden"])
    if missing or forbidden:
        raise ValueError(f"{folder}: raw drag marker contract failed: missing={missing}, forbidden={forbidden}")
    windows, idle, drag = parse_windows(serial)
    pixels = verify_drag(folder, resolution)
    timing = re.findall(r"^\[INPUT-TIMING\] (.+)$", (folder / "run.log").read_text(), re.M)
    if len(timing) != 1:
        raise ValueError(f"{folder}: missing or duplicate drag input timing")
    event = load_drag_json(timing[0])
    if (not isinstance(event, dict) or event.get("phase") != "window-drag"
            or type(event.get("wall_ns")) is not int or event["wall_ns"] <= 0):
        raise ValueError(f"{folder}: invalid drag input timing")
    if event["wall_ns"] < minimum_drag_input_ns(suite["run"]["actions"]):
        raise ValueError(f"{folder}: drag input timing is shorter than its scheduled motion")
    rates = {
        "late_work_percent": 100 * drag["work_late"] / drag["work"]["samples"],
        "long_gap_percent": 100 * drag["gaps_over_two_periods"] / drag["gap"]["samples"],
    }
    limits = {"late_work_percent": late_work, "long_gap_percent": long_gap}
    violations = [name for name, rate in rates.items()
                  if limits[name] is not None and rate > limits[name]]
    return {"metadata": metadata, "resolution": resolution, "windows": windows,
            "startup": windows[0], "idle": idle, "drag": {**drag, **rates},
            "drag_input_wall_ns": event["wall_ns"], "limits": limits,
            "limit_violations": violations, **pixels}


def compare_drag_boots(first, boot):
    baseline, current = first["metadata"], boot["metadata"]
    if (baseline["image"]["sha256"] != current["image"]["sha256"]
            or any(baseline[key] != current[key] for key in ("host", "clock", "tools"))
            or baseline["guest"].get("apic_mode") != current["guest"].get("apic_mode")):
        raise ValueError("reference host, image or clock changed between boots")
    if (first["calculator_patch_sha256"] != boot["calculator_patch_sha256"]
            or first["pixel_patches_sha256"] != boot["pixel_patches_sha256"]):
        raise ValueError("sampled client stack pixels changed between boots")


def fixture_config(resolution):
    default = (ROOT / "assets/dwm/default.toml").read_text()
    config = default
    if resolution != RESOLUTIONS["1920x1080"]:
        width, height = resolution
        config, count = re.subn(r"(?m)^\[display\]\nwidth\s*=\s*0\nheight\s*=\s*0$",
                                f"[display]\nwidth = {width}\nheight = {height}", default)
        if count != 1:
            raise ValueError("expected one default display section with a boot-mode fallback")
    config += "\n[diagnostics]\nperformance = true\n"
    expected = tomllib.loads(default)
    if resolution != RESOLUTIONS["1920x1080"]:
        expected["display"] = dict(zip(("width", "height"), resolution, strict=True))
    expected["diagnostics"] = {"performance": True}
    if tomllib.loads(config) != expected:
        raise ValueError("cadence fixture must preserve default effects and window geometry")
    return config


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--iso", type=Path, help="reuse a DWM image built by this scene")
    parser.add_argument("--accel", choices=("kvm", "tcg"), default="kvm")
    parser.add_argument("--cpus", type=int, default=4)
    parser.add_argument("--boots", type=int, default=5)
    parser.add_argument("--resolution", choices=tuple(RESOLUTIONS), default="1920x1080")
    parser.add_argument("--apic-mode", choices=APIC_MODES,
                        help="require a specific guest APIC mode with KVM")
    parser.add_argument("--pin-vcpus", help="comma-separated host CPUs in guest order; also sample settled idle CPU time")
    parser.add_argument("--max-late-work-percent", type=float,
                        help="maximum percent of work samples exceeding the frame period in each boot")
    parser.add_argument("--max-long-gap-percent", type=float,
                        help="maximum percent of publication gaps exceeding two periods in each boot")
    args = parser.parse_args()
    args.resolution = RESOLUTIONS[args.resolution]
    if args.apic_mode and args.accel != "kvm":
        parser.error("--apic-mode requires --accel kvm")
    if args.pin_vcpus:
        try:
            args.pin_vcpus = list(map(int, args.pin_vcpus.split(",")))
        except ValueError:
            parser.error("--pin-vcpus requires comma-separated host CPU IDs")
        if (not sys.platform.startswith("linux") or len(args.pin_vcpus) != args.cpus
                or len(set(args.pin_vcpus)) != args.cpus
                or not set(args.pin_vcpus).issubset(os.sched_getaffinity(0))):
            parser.error("--pin-vcpus requires one distinct allowed Linux CPU per --cpus")
    if any(value is not None and not 0 <= value <= 100
           for value in (args.max_late_work_percent, args.max_long_gap_percent)):
        parser.error("cadence budget percentages must be in [0, 100]")
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)
    if args.boots < 1 or any(output.iterdir()):
        parser.error("use at least one boot and a fresh output directory")
    iso = args.iso.resolve() if args.iso else None
    overlay = output / "overlay"
    if iso is None:
        config = overlay / "system/share/dwm/default.toml"
        config.parent.mkdir(parents=True)
        config.write_text(fixture_config(args.resolution))
    runs = []
    for index in range(1, args.boots + 1):
        folder = output / f"boot-{index:02d}"
        print(f"DWM cadence boot {index}/{args.boots}: {folder}", flush=True)
        result = run_boot(folder, iso, overlay, args)
        if iso is None:
            iso = ROOT / "build/microkernel.iso"
        if index == 1:
            check_iso(iso, "dwm")
        result["verified_image_profile"] = "dwm"
        (folder / "result.json").write_text(json.dumps(result, indent=2) + "\n")
        if runs:
            compare_drag_boots(runs[0], result)
        runs.append(result)
        print(f"  idle published {result['idle']['presented']}/{WINDOW_FRAMES}, "
              f"drag gap p95 upper {result['drag']['gap']['p95_upper_ms']} ms", flush=True)
    (output / "series.json").write_text(json.dumps(runs, indent=2) + "\n")
    failed = [f"boot-{index:02d}: {', '.join(run['limit_violations'])}"
              for index, run in enumerate(runs, 1) if run["limit_violations"]]
    if failed:
        print("Cadence limits exceeded in " + "; ".join(failed), file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
