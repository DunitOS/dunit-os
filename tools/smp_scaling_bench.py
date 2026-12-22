#!/usr/bin/env python3
"""Measure checked CPU scaling, terminal boot and idle via the QEMU harness."""

import argparse
from collections import Counter
from itertools import pairwise
import json
from math import isfinite
import os
from pathlib import Path
import re
from statistics import median
import subprocess
import sys

from deadline_bench import READY, WAKE_LIMIT_NS, counters, uint
from performance_baseline import boot_spread
from qemu_test import forbidden_marker_hits
from test_smp_dispatch import read_manifest
from test_smp_boot import verify_hardware
from dunit_cli import ROOT

TOPOLOGIES = (1, 2, 4, 8)
LANES = 8
ITERATIONS = 1 << 24
TRIALS = 6
IDLE_SECONDS = 5
COMPILE = "exec /system/bin/tcc /assets/tcc/smp_scaling.c -o /tmp/scale"


def load_scaling_json(text):
    """Decode CPU measurements without ambiguous keys or nonfinite numbers."""
    def unique_keys(items):
        data = dict(items)
        if len(data) != len(items):
            raise ValueError("duplicate key in CPU evidence")
        return data

    def finite_number(token):
        number = float(token)
        if not isfinite(number):
            raise ValueError("nonfinite number in CPU evidence")
        return number

    return json.loads(text, object_pairs_hook=unique_keys,
                      parse_float=finite_number, parse_constant=finite_number)


def manifest(cpus, mode, clock="hpet"):
    dispatch = 1 if mode == "parked" else cpus
    run = f"exec /tmp/scale {dispatch}" + (" plain" if mode == "production" else "")
    if mode == "production":
        suite = read_manifest("registry_production")
        suite["required"].remove("[CLOCK] source=hpet")
    else:
        suite = read_manifest("irq_progress" if mode == "parked" else "waitset")
        idle = f"exec /app/waitset_test idle {cpus}"
        suite["run"]["cmd"].insert(0, idle)
        suite["required"] += [
            "[DEADLINE] idle wait delivered", f"[CLOCK-SMP] bracketed_cpus={cpus}",
            "[CLOCK-PROBE] IRQ-off counter progress >=2000000 ns, PIT delivery unchanged OK",
        ]
        if cpus > 1:
            suite["required"].append("[REMOTE-STOP] AP CPL3 IPI stop, root restore and wait publication OK")
    suite["run"]["cmd"] += [COMPILE, run]
    suite["required"] += [
        READY, f"[CLOCK] source={clock}", "[SMP-SCALING] all checks passed",
        "[PROCESS-RUN] VFS handles clean",
    ]
    suite["forbidden"] += [
        "[PANIC]", "[SMP-SCALING] FAIL", "[PROCESS-RUN] VFS handles leaked",
        {"marker": "[USER-FAULT]", "after": READY},
    ]
    if dispatch > 1:
        suite["required"].append(f"[SMP-DISPATCH] dispatch_cpus={dispatch}")
    else:
        suite["forbidden"].append("[SMP-DISPATCH]")
    actions = suite["run"].setdefault("command_actions", {})
    for command in suite["run"]["cmd"]:
        exit_marker = f"[EXEC] {command.split()[1]} returned code=0"
        actions.setdefault(command, [{"wait_marker": exit_marker, "timeout": 100}])
        suite["required"].append(exit_marker)
    return suite


def max_overlapping_cpus(intervals):
    events = []
    for start, end, first, last in intervals:
        if first == last:
            events.extend(((start, 1, first), (end, -1, first)))
    active = Counter()
    peak = 0
    for _, change, cpu in sorted(events):
        active[cpu] += change
        if not active[cpu]:
            del active[cpu]
        peak = max(peak, len(active))
    return peak


def scaling_trials(serial, dispatch, trace, clock="hpet"):
    records = re.split(r"^\[STDOUT\] \[SMP-SCALING\] scene=", serial, flags=re.M)
    if len(records) != TRIALS * 2 + 1:
        raise ValueError("wrong number of scaling trials")
    if re.search(r"^\[STDOUT\] \[SMP-LANE\] ", records[0], re.M):
        raise ValueError("worker lane appeared before any scaling trial")
    trials = []
    seen = {"fixed": set(), "jobs": set()}
    for part, expected in zip(records[1:], ((s, i) for i in range(TRIALS)
                                            for s in ("fixed", "jobs")), strict=True):
        header = re.fullmatch(r"(\w+) trial=(\d+) workers=(\d+) work=(\d+) begin=(\d+) end=(\d+)",
                              part.partition("\n")[0])
        if not header:
            raise ValueError("malformed scaling trial")
        scene = header[1]
        index, workers, work, started, ended = map(int, header.groups()[1:])
        if ((scene, index) != expected or workers != (LANES if scene == "fixed" else dispatch)
                or work != workers * ITERATIONS or not 0 < started < ended):
            raise ValueError("scaling trial does not match the requested work")
        rows = re.findall(r"^\[STDOUT\] \[SMP-LANE\] lane=(\d+) sum=(\d+) "
                          r"a=([\d,-]+) b=([\d,-]+)$", part, flags=re.M)
        lane_count = len(re.findall(r"^\[STDOUT\] \[SMP-LANE\] ", part, re.M))
        if lane_count != len(rows) or [int(row[0]) for row in rows] != list(range(workers)):
            raise ValueError("missing, malformed or duplicate worker lanes")
        lanes = []
        migrations = 0
        for lane, checksum, first, second in rows:
            first_step = int(lane) * ITERATIONS
            expected_sum = ITERATIONS * (2 * first_step + ITERATIONS - 1 + 255) // 2
            if int(checksum) != expected_sum:
                raise ValueError("incorrect lane checksum")
            slices = [list(map(int, item.split(","))) for item in (first, second)]
            previous = started
            cpus = []
            for start, end, cpu0, cpu1 in slices:
                if (not previous <= start <= end <= ended
                        or (start == end and clock != "pit")):
                    raise ValueError("invalid lane timestamps")
                previous = end
                cpus += [cpu0, cpu1]
            if trace and any(cpu not in range(dispatch) for cpu in cpus):
                raise ValueError(f"worker ran outside {dispatch} dispatch CPUs: {cpus}")
            if not trace and cpus != [-1] * 4:
                raise ValueError("production worker unexpectedly used smoke tracing")
            if trace:
                migrations += sum(before != after for before, after in pairwise(cpus))
                if index:
                    seen[scene].update(cpus)
            lanes.append(slices)
        peak = max_overlapping_cpus([span for lane in lanes for span in lane]) if trace else None
        trials.append({
            "scene": scene, "trial": index, "workers": workers, "iterations": work,
            "begin_ns": started, "elapsed_ns": ended - started,
            "observed_migrations": migrations if trace else None,
            "overlapping_cpus": peak, "lanes": lanes,
        })
    if trace:
        for scene, cpus in seen.items():
            if cpus != set(range(dispatch)):
                raise ValueError(f"{scene}: only used CPUs {sorted(cpus)} of {dispatch}")
            if dispatch > 1 and max(t["overlapping_cpus"] for t in trials
                                    if t["scene"] == scene and t["trial"]) < 2:
                raise ValueError(f"{scene}: no cross-CPU overlap observed")
    return trials


def guest_idle(serial, online):
    rows = re.findall(r"^\[STDOUT\] \[DEADLINE\] (\{[^\n]*)$", serial, re.M)
    if len(rows) != 1:
        raise ValueError("missing isolated guest idle trial")
    row = load_scaling_json(rows[0])
    if (row.get("scene") != "idle" or not uint(row.get("trial")) or row["trial"] != 0
            or not uint(row.get("pit")) or row["pit"] == 0
            or not uint(row.get("span_ns")) or row["span_ns"] < 1_003_000_000
            or not counters(row.get("lapic"), online) or row["lapic"][0] != 0
            or any(count > 1 for count in row["lapic"])
            or not counters(row.get("overshoot_ns"), 1) or row["overshoot_ns"][0] >= WAKE_LIMIT_NS
            or not counters(row.get("worker_chunks"), 4) or any(row["worker_chunks"])):
        raise ValueError(f"unexpected guest idle IRQ or wake counts: {row}")
    return row


def verify(serial, metadata, online, mode, host_cpus, accel, clock="hpet"):
    dispatch = 1 if mode == "parked" else online
    guest = metadata["guest"]
    measurement = metadata["measurements"]
    idle = measurement["idle_vcpus"]
    ready = measurement["launch_to_ready_wall_ms"]
    result = metadata["result"]
    if (result["ok"] is not True or result["missing"] != [] or result["forbidden"] != []
            or any(not uint(guest.get(field)) or guest[field] != online for field in (
                "requested_vcpus", "emulator_vcpus", "kernel_online_cpus"))
            or f"accel={accel}" not in guest["machine"].split(",")
            or not uint(guest.get("dispatch_cpus")) or guest["dispatch_cpus"] != dispatch
            or metadata["clock"]["guest_source"] != clock
            or metadata["clock"]["guest_resolution_ns"] != {"hpet": 10, "pit": 10_000_000}[clock]
            or not counters(guest["vcpu_host_cpus"], online) or guest["vcpu_host_cpus"] != host_cpus
            or len(idle["vcpus"]) != online
            or any(not uint(sample.get("index")) or sample["index"] != i
                   or not counters(sample.get("host_affinity"), 1) or sample["host_affinity"] != [cpu]
                   or not uint(sample.get("runtime_ns"))
                   for i, (sample, cpu) in enumerate(zip(idle["vcpus"], host_cpus, strict=True)))
            or not uint(idle["wall_ns"]) or idle["wall_ns"] < IDLE_SECONDS * 1_000_000_000
            or not (uint(ready) or (type(ready) is float and isfinite(ready))) or ready <= 0):
        raise ValueError("boot, clock, topology or idle metadata mismatch")
    suite = manifest(online, mode, clock)
    missing = [marker for marker in suite["required"] if marker not in serial]
    forbidden = forbidden_marker_hits(serial, suite["forbidden"])
    if missing or forbidden:
        raise ValueError(f"raw CPU marker contract failed: missing={missing}, forbidden={forbidden}")
    verify_hardware(serial, online)
    lines = serial.splitlines()
    exit_line = "[EXEC] /tmp/scale returned code=0"
    if lines.count(exit_line) != 1:
        raise ValueError("missing or duplicate scaling process exit")
    end = lines.index(exit_line)
    if "[PROCESS-RUN] VFS handles clean" not in lines[end + 1:]:
        raise ValueError("missing scaling process retirement")
    evidence = ("[STDOUT] [SMP-SCALING] scene=", "[STDOUT] [SMP-LANE] ", "[STDOUT] [DEADLINE] {")
    if any(line.startswith(evidence) for line in lines[end + 1:]):
        raise ValueError("unexpected CPU evidence after scaling process exit")
    before_exit = "\n".join(lines[:end])
    trace = mode != "production"
    return {
        "metadata": metadata,
        "guest_idle": guest_idle(before_exit, online) if trace else None,
        "trials": scaling_trials(before_exit, dispatch, trace, clock),
    }


def summarize(results, accel, mode):
    totals = {}
    for n, boots in results.items():
        dispatch = 1 if mode == "parked" else n
        if not boots:
            raise ValueError(f"{n} vCPUs: no verified boots")
        groups = {"fixed": [], "jobs": []}
        boot_medians = {"fixed": [], "jobs": []}
        for index, boot in enumerate(boots, start=1):
            per_boot = {"fixed": [], "jobs": []}
            for trial in boot["trials"]:
                scene, number, elapsed = (trial[key] for key in ("scene", "trial", "elapsed_ns"))
                samples = per_boot.get(scene)
                if (samples is None or type(number) is not int or number != len(samples)
                        or type(elapsed) is not int or elapsed <= 0):
                    raise ValueError(f"{n} vCPUs boot {index}: invalid CPU timing trial")
                samples.append(elapsed)
            for scene, samples in per_boot.items():
                if len(samples) != TRIALS:
                    raise ValueError(f"{n} vCPUs boot {index}: expected {TRIALS} {scene} trials")
                measured = samples[1:]
                groups[scene].extend(measured)
                boot_medians[scene].append(median(measured))
        fixed = groups["fixed"]
        totals[n] = {
            "fixed_median_ns": median(fixed),
            "fixed_range_ns": [min(fixed), max(fixed)],
            "jobs_per_second": dispatch * 1e9 / median(groups["jobs"]),
            "boot_ready_ms": [b["metadata"]["measurements"]["launch_to_ready_wall_ms"] for b in boots],
            "between_boots": {
                "boots": len(boots),
                "timed_trials_per_scene_per_boot": TRIALS - 1,
                "fixed_elapsed_ns": boot_spread(boot_medians["fixed"]),
                "independent_jobs_per_second": boot_spread([
                    dispatch * 1e9 / duration for duration in boot_medians["jobs"]
                ]),
            },
        }
    if accel == "kvm" and mode == "dispatch" and 1 in totals:
        for n, row in totals.items():
            row["speedup"] = totals[1]["fixed_median_ns"] / row["fixed_median_ns"]
            row["efficiency"] = row["speedup"] / n
    return totals


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--iso", type=Path, help="reuse an ISO with the matching boot mode and fixture")
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--accel", choices=("kvm", "tcg"), required=True)
    parser.add_argument("--mode", choices=("dispatch", "parked", "production"), default="dispatch")
    parser.add_argument("--clock", choices=("hpet", "pit"), default="hpet",
                        help="select PIT fallback for the production control")
    parser.add_argument("--cpus", type=int, nargs="+", choices=TOPOLOGIES)
    parser.add_argument("--host-cpus", type=int, nargs="+", required=True)
    parser.add_argument("--boots", type=int, default=1)
    parser.add_argument("--require-kvm-witness", action="store_true",
                        help="fail a boot without live Linux KVM descriptor and vCPU-affinity evidence")
    args = parser.parse_args()
    topologies = args.cpus or (TOPOLOGIES if args.mode == "dispatch" else (4,))
    if len(set(topologies)) != len(topologies) or not 1 <= args.boots <= 20:
        parser.error("use distinct topologies and 1–20 cold boots per size")
    if args.mode != "dispatch" and tuple(topologies) != (4,):
        parser.error("parked and production checks use four hardware vCPUs")
    if args.require_kvm_witness and (sys.platform != "linux" or args.accel != "kvm"
                                     or args.iso is None or args.clock != "hpet"):
        parser.error("--require-kvm-witness requires Linux, --accel kvm, an explicit --iso and HPET")
    if args.clock == "pit" and args.mode != "production":
        parser.error("PIT fallback is a production control")
    if (len(args.host_cpus) < max(topologies) or len(set(args.host_cpus)) != len(args.host_cpus)
            or not set(args.host_cpus).issubset(os.sched_getaffinity(0))):
        parser.error("provide enough distinct allowed host CPU IDs")
    output = args.output.resolve()
    iso = args.iso.resolve() if args.iso else None
    results = {n: [] for n in topologies}
    image_hash = None
    for boot in range(args.boots):
        sizes = topologies if boot % 2 == 0 else reversed(topologies)
        for n in sizes:
            folder = output / f"{n}cpu-{boot + 1:02d}"
            folder.mkdir(parents=True, exist_ok=True)
            markers = folder / "markers.json"
            markers.write_text(json.dumps(manifest(n, args.mode, args.clock), indent=2) + "\n")
            metadata_path = folder / "metadata.json"
            host_cpus = args.host_cpus[:n]
            command = [
                sys.executable, str(ROOT / "tools/qemu_test.py"),
                *(["--iso", str(iso)] if iso else ["--build"]),
                "--markers-file", str(markers), "--workdir", str(folder),
                "--performance-record", str(metadata_path), "--qmp-transport", "stdio",
                "--accel", args.accel, "--cpus", str(n),
                "--pin-vcpus", ",".join(map(str, host_cpus)), "--idle-vcpu-seconds", str(IDLE_SECONDS),
                "--post-boot-delay", "2", "--boot-timeout", "150", "--cmd-timeout", "120",
                "--timeout", "360",
            ]
            if args.require_kvm_witness:
                command.append("--require-kvm-witness")
            if args.clock == "pit":
                command += ["--qemu-arg=-machine", "--qemu-arg=hpet=off"]
            print(f"[SMP-SCALING] {args.mode} {args.accel} {n} vCPUs, boot {boot + 1}", flush=True)
            with (folder / "run.log").open("w") as log:
                subprocess.run(command, cwd=ROOT, stdout=log, stderr=subprocess.STDOUT, check=True)
            if iso is None:
                iso = ROOT / "build/microkernel.iso"
            metadata = load_scaling_json(metadata_path.read_text())
            if args.require_kvm_witness:
                from kvm_witness import SCHEMA_VERSION

                witness = metadata["host"].get("kvm_witness")
                version = witness.get("schema_version") if isinstance(witness, dict) else None
                if type(version) is not int or version != SCHEMA_VERSION:
                    raise ValueError("missing required live KVM witness in boot metadata")
            sha = metadata["image"]["sha256"]
            if image_hash is None:
                image_hash = sha
            elif sha != image_hash:
                raise ValueError("the boot series changed ISO")
            serial = (folder / "qemu-serial.full.log").read_text()
            results[n].append(verify(serial, metadata, n, args.mode, host_cpus, args.accel,
                                     args.clock))
            (output / "results.json").write_text(json.dumps(results, indent=2) + "\n")
    summary = summarize(results, args.accel, args.mode)
    (output / "summary.json").write_text(json.dumps(summary, indent=2) + "\n")
    for n, row in summary.items():
        print(f"{n} vCPUs: {row['fixed_median_ns'] / 1e6:.2f} ms fixed, "
              f"{row['jobs_per_second']:.1f} independent jobs/s", flush=True)


if __name__ == "__main__":
    main()
