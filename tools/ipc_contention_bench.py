#!/usr/bin/env python3
"""Run fixed-work IPC pairs and opt-in I/O profiling through qemu_test.py."""

import argparse
from functools import lru_cache
import json
from pathlib import Path
import re
from statistics import median
import subprocess
import sys

from ipc_copy_bench import (
    BUILD_COMMAND, EXIT_MARKER, READY_MARKER, ROOT, ROUNDS, TRIALS,
    expected_checksums,
)
from rss_probe import PAGE_BYTES, RECORD as RSS_RECORD, snapshot

CASES = {
    "inline-up": ("inline", 16 * 1024, 3, 1),
    "inline-single": ("inline", 16 * 1024, 1, 4),
    "inline-smp": ("inline", 16 * 1024, 3, 4),
    "shared-smp": ("shared", 64 * 1024, 3, 4),
    "fresh-smp": ("fresh", 64 * 1024, 3, 4),
}
CHECKSUMS = lru_cache(maxsize=None)(expected_checksums)
LOCK_SCOPES = {"inbox", "shared_registry", "ahci_transfer", "virtio_transfer"}


def contract(mode, size, clients, cpus, profiled):
    run = f"exec /tmp/ipc-copy group {mode} {size} {clients}"
    if profiled:
        run += " profile"
    compiled = "[EXEC] /system/bin/tcc returned code=0"
    required = [
        READY_MARKER, compiled, EXIT_MARKER, "[CLOCK] source=hpet",
        f"[IPC-GROUP] mode={mode} clients={clients} profile={int(profiled)} all checks passed",
    ]
    forbidden = [
        "[PANIC]", "[IPC-COPY-BENCH] FAIL", "[PROCESS-RUN] VFS handles leaked",
        {"marker": "[USER-FAULT]", "after": READY_MARKER},
    ]
    if cpus > 1:
        required.append(f"[SMP-DISPATCH] dispatch_cpus={cpus}")
    else:
        forbidden.append("[SMP-DISPATCH]")
    (required if profiled else forbidden).append("[IO-PROFILE]")
    return {
        "run": {
            "config": "limine_test_terminal.conf",
            "cmd": [BUILD_COMMAND, run],
            "command_actions": {
                BUILD_COMMAND: [{"wait_marker": compiled, "timeout": 60}],
                run: [{"wait_marker": EXIT_MARKER, "timeout": 180}],
            },
        },
        "required": required,
        "forbidden": forbidden,
    }


def profiles(serial, cpus, expected):
    rows = []
    keys = (
        "attempts", "samples", "contended", "wait", "wait_max", "elapsed",
        "elapsed_max", "irq_count", "irq_max_ns",
    )
    for cpu, scope, unit, counts in re.findall(
        r"\[IO-PROFILE\] cpu=(\d+) scope=(\w+) unit=(tsc|ns) ([^\r\n]+)", serial,
    ):
        values = dict(item.split("=", 1) for item in counts.split())
        if (tuple(values) != keys or int(cpu) >= cpus
                or (unit == "tsc") != (scope in LOCK_SCOPES)):
            raise ValueError("malformed I/O profile")
        row = {key: int(value) for key, value in values.items()}
        if unit == "tsc" and (row["irq_count"] or row["irq_max_ns"]):
            raise ValueError(f"unexpected IRQ timing for lock scope {scope}")
        if not (0 < row["samples"] <= row["attempts"] and 0 <= row["contended"] <= row["samples"]
                and 0 <= row["wait_max"] <= row["wait"]
                and 0 <= row["elapsed_max"] <= row["elapsed"]
                and 0 <= row["irq_max_ns"] <= row["elapsed_max"]):
            raise ValueError(f"inconsistent I/O profile for {scope}: {row}")
        rows.append({"cpu": int(cpu), "scope": scope, "unit": unit, **row})
    if not expected.issubset({row["scope"] for row in rows}):
        raise ValueError("required I/O profile scopes did not run")
    if len({(row["cpu"], row["scope"]) for row in rows}) != len(rows):
        raise ValueError("duplicate I/O profiles")
    return rows


def verify(serial, metadata, mode, size, clients, cpus, profiled):
    if any(metadata["guest"][key] != cpus for key in (
        "emulator_vcpus", "kernel_online_cpus", "dispatch_cpus",
    )):
        raise ValueError("guest CPU topology mismatch")
    if "[PROCESS-RUN] VFS handles clean" not in serial.split(EXIT_MARKER, 1)[1]:
        raise ValueError("missing cleanup after IPC group exit")
    group = [tuple(map(int, match)) for match in re.findall(r"\[IPC-GROUP\] trial=(\d+) ns=(\d+)", serial)]
    if [trial for trial, _ in group] != list(range(TRIALS)):
        raise ValueError("missing group time samples")
    lanes = [tuple(map(int, match)) for match in re.findall(
        r"\[IPC-LANE\] trial=(\d+) lane=(\d+) pid=(\d+) ns=(\d+) checksum=(\d+)", serial,
    )]
    if [(trial, lane) for trial, lane, *_ in lanes] != [
        (trial, lane) for trial in range(TRIALS) for lane in range(clients)
    ]:
        raise ValueError("missing client time samples")
    pids = [row[2] for row in lanes[:clients]]
    if len(set(pids)) != clients:
        raise ValueError("incorrect client PID set")
    checksums = CHECKSUMS(size)
    for trial, lane, pid, elapsed, checksum in lanes:
        if pid != pids[lane] or checksum != checksums[trial] or not 0 < elapsed <= group[trial][1]:
            raise ValueError(f"invalid client work or time in trial {trial} lane {lane}")
    rss = [snapshot(match[0]) for match in re.finditer(RSS_RECORD, serial)]
    if len(rss) != 2 * clients or {row["pid"] for row in rss} != set(pids):
        raise ValueError("missing per-client RSS snapshots")
    for pid in pids:
        live, closed = [row for row in rss if row["pid"] == pid]
        expected = size // PAGE_BYTES if mode == "shared" else 0
        if (live["borrowed_pages"], closed["borrowed_pages"]) != (expected, 0):
            raise ValueError(f"unexpected retained shared mappings in PID {pid}")
    expected = {"inbox", "inline_send", "inline_receive"}
    if mode == "fresh":
        expected |= {"shared_registry", "shared_create", "shared_map", "unmap", "attach_send", "attach_receive"}
    return {
        "group_ns": [elapsed for _, elapsed in group],
        "median_group_ns": median(elapsed for _, elapsed in group[1:]),
        "lane_rows": lanes,
        "rss": rss,
        "profiles": profiles(serial, cpus, expected) if profiled else [],
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--iso", required=True, type=Path, help="full terminal smoke ISO")
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--case", choices=CASES, action="append")
    parser.add_argument("--accel", choices=("kvm", "tcg"), default="kvm")
    parser.add_argument("--profile", choices=("both", "off", "on"), default="both")
    args = parser.parse_args()
    output = args.output.resolve()
    results = {}
    for case in dict.fromkeys(args.case or CASES):
        mode, size, clients, cpus = CASES[case]
        for profiled in ((False, True) if args.profile == "both" else (args.profile == "on",)):
            name = f"{case}-{'profiled' if profiled else 'plain'}"
            folder = output / name
            folder.mkdir(parents=True, exist_ok=True)
            markers = folder / "markers.json"
            markers.write_text(json.dumps(contract(mode, size, clients, cpus, profiled), indent=2) + "\n")
            meta_path = folder / "metadata.json"
            print(f"[IPC-CONTENTION] {name} ({folder})", flush=True)
            with (folder / "run.log").open("w") as log:
                subprocess.run([
                    sys.executable, str(ROOT / "tools/qemu_test.py"), "--iso", str(args.iso.resolve()),
                    "--markers-file", str(markers), "--workdir", str(folder),
                    "--performance-record", str(meta_path), "--qmp-transport", "stdio",
                    "--accel", args.accel, "--cpus", str(cpus), "--boot-timeout", "120",
                    "--cmd-timeout", "190", "--timeout", "280",
                ], cwd=ROOT, stdout=log, stderr=subprocess.STDOUT, check=True)
            meta = json.loads(meta_path.read_text())
            serial = (folder / "qemu-serial.full.log").read_text()
            result = verify(serial, meta, mode, size, clients, cpus, profiled)
            results[name] = {"metadata": meta, "mode": mode, "bytes": size, "clients": clients, **result}
            (output / "results.json").write_text(json.dumps(results, indent=2) + "\n")
            print(f"{name}: median {result['median_group_ns'] / 1e6:.2f} ms "
                  f"for {clients * ROUNDS} round trips", flush=True)


if __name__ == "__main__":
    main()
