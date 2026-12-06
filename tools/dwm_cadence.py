#!/usr/bin/env python3
"""Measure idle and sustained window-drag publication in the native desktop."""

import argparse
import hashlib
import json
from pathlib import Path
import re
import statistics
import subprocess
import sys

from check_image_profile import check_iso
from test_dwm_window_actions import ROOT, actions

BINS = 65
WINDOW_FRAMES = 128
RESOLUTION = (1920, 1080)


def contract(folder):
    markers = json.loads((ROOT / "tools/dwm_release_markers.json").read_text())
    markers["description"] = "Measure settled idle and drag with Calculator, Files and Terminal open."
    markers["required"] += ["[DISPLAY] backend: bochs-vbe", "[PERF-CADENCE] seq=1 frames=128",
                            "gui_calc: surface presented OK", "[GUI-PRESENT] app=gui_files",
                            "[GUI-PRESENT] app=gui_terminal"]
    markers["run"] = {"actions": actions(folder, "cadence")}
    return markers


def verify_drag(folder):
    # Compare an interior Calculator patch. It includes controls and avoids
    # both the software cursor at the title bar and the window shadow.
    def patch(file, x, y):
        raw = file.read_bytes()
        header = re.match(rb"P6\s+(\d+)\s+(\d+)\s+255\s", raw)
        if not header or tuple(map(int, header.groups())) != RESOLUTION:
            raise ValueError(f"{file}: expected 1920x1080 QEMU capture")
        width, height = RESOLUTION
        pixels = memoryview(raw)[header.end():]
        if len(pixels) != 3 * width * height:
            raise ValueError(f"{file}: truncated capture")
        offsets = [(row * width + x) * 3 for row in range(y, y + 40)]
        return b"".join(pixels[offset:offset + 60 * 3] for offset in offsets)

    before = patch(folder / "before-drag.ppm", 106, 150)
    after = patch(folder / "after-drag.ppm", 106 + 288, 150)
    old = patch(folder / "after-drag.ppm", 106, 150)
    if len({before[p:p + 3] for p in range(0, len(before), 3)}) < 4 or after != before or old == before:
        raise ValueError(f"{folder}: Calculator pixels did not move by the expected 288 pixels")
    return hashlib.sha256(before).hexdigest()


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


def parse_windows(serial):
    def fields(marker):
        records = {}
        for line in re.findall(rf"\[{marker}\] ([^\r\n]+)", serial):
            row = dict(item.split("=", 1) for item in line.split())
            sequence = int(row.pop("seq"))
            if sequence != len(records):
                raise ValueError(f"{marker}: invalid report sequence {sequence}")
            records[sequence] = row
        return records

    server = fields("PERF-SERVER")
    cadence = fields("PERF-CADENCE")
    # QEMU can quit between the two lines of the final report. The required
    # completion windows must have both records.
    incomplete = set(server) - set(cadence)
    if incomplete not in (set(), {len(cadence)}) or set(cadence) - set(server):
        raise ValueError("performance reports do not pair by sequence")
    windows = []
    for seq, row in cadence.items():
        s = server[seq]
        work = [int(item) for item in row.pop("work_bins").split(",")]
        gaps = [int(item) for item in row.pop("gap_bins").split(",")]
        w = {name: int(value) for name, value in row.items()}
        if (len(work) != BINS or len(gaps) != BINS or min(work + gaps) < 0
                or w["frames"] != int(s["frames"]) or w["frames"] not in range(1, WINDOW_FRAMES + 1)
                or sum(work) != w["frames"] or not 0 <= w["presented"] <= w["frames"]
                or sum(gaps) > max(0, w["presented"] - 1)
                or not 0 <= w["work_late"] <= sum(work)
                or not 0 <= w["gaps_over_two_periods"] <= sum(gaps)
                or int(s["clock_failures"]) or int(s["lost"]) > int(seq == 0)):
            raise ValueError(f"bad cadence window {seq}")
        windows.append({**w, "seq": seq, "work_bins": work, "gap_bins": gaps,
                        "pointer": int(s["pointer"]), "lost": int(s["lost"]),
                        "present_pixels": int(s["present_pixels"])})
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
    manifest.write_text(json.dumps(contract(folder), indent=2) + "\n")
    source = ["--iso", str(iso)] if iso else ["--build", "--image-profile", "dwm",
                                              "--config", "limine_dwm.conf", "--initrd-overlay", str(overlay)]
    with (folder / "run.log").open("w") as log:
        subprocess.run([sys.executable, str(ROOT / "tools/qemu_test.py"), *source,
            "--markers-file", str(manifest), "--workdir", str(folder),
            "--performance-record", str(folder / "metadata.json"), "--qmp-transport", "stdio",
            "--ready-marker", "gui_server: desktop ready", "--post-boot-delay", "0",
            "--accel", args.accel, "--cpus", str(args.cpus), "--timeout", "150",
        ], cwd=ROOT, stdout=log, stderr=subprocess.STDOUT, check=True)
    metadata = json.loads((folder / "metadata.json").read_text())
    guest = metadata["guest"]
    if (guest["machine"] != f"q35,accel={args.accel}"
            or any(guest[key] != args.cpus for key in (
                "requested_vcpus", "emulator_vcpus", "kernel_online_cpus", "dispatch_cpus"))):
        raise ValueError(f"{folder}: unexpected VM topology")
    serial = (folder / "qemu-serial.full.log").read_text()
    windows, idle, drag = parse_windows(serial)
    pixels = verify_drag(folder)
    timing = re.findall(r"^\[INPUT-TIMING\] (.+)$", (folder / "run.log").read_text(), re.M)
    if len(timing) != 1 or (event := json.loads(timing[0]))["phase"] != "window-drag":
        raise ValueError(f"{folder}: missing drag input timing")
    return {"metadata": metadata, "windows": windows, "startup": windows[0],
            "idle": idle, "drag": drag, "drag_input_wall_ns": event["wall_ns"],
            "calculator_patch_sha256": pixels}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--iso", type=Path, help="reuse a DWM image built by this scene")
    parser.add_argument("--accel", choices=("kvm", "tcg"), default="kvm")
    parser.add_argument("--cpus", type=int, default=4)
    parser.add_argument("--boots", type=int, default=5)
    args = parser.parse_args()
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)
    if args.boots < 1 or any(output.iterdir()):
        parser.error("use at least one boot and a fresh output directory")
    iso = args.iso.resolve() if args.iso else None
    overlay = output / "overlay"
    if iso is None:
        config = overlay / "system/share/dwm/default.toml"
        config.parent.mkdir(parents=True)
        config.write_text((ROOT / "assets/dwm/default.toml").read_text() +
                          "\n[diagnostics]\nperformance = true\n")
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
            first, current = runs[0]["metadata"], result["metadata"]
            if (first["image"]["sha256"] != current["image"]["sha256"]
                    or any(first[key] != current[key] for key in ("host", "clock", "tools"))):
                raise ValueError("reference host, image or clock changed between boots")
        runs.append(result)
        print(f"  idle published {result['idle']['presented']}/{WINDOW_FRAMES}, "
              f"drag gap p95 upper {result['drag']['gap']['p95_upper_ms']} ms", flush=True)
    (output / "series.json").write_text(json.dumps(runs, indent=2) + "\n")


if __name__ == "__main__":
    main()
