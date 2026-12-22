#!/usr/bin/env python3
"""Run fixed-work IPC pairs and opt-in I/O profiling through qemu_test.py."""

import argparse
from functools import lru_cache
import json
from math import isfinite
from pathlib import Path
import re
from statistics import median
import subprocess
import sys

from ipc_copy_bench import (
    BUILD_COMMAND, EXIT_MARKER, READY_MARKER, ROOT, ROUNDS, TRIALS,
    expected_checksums,
)
from qemu_test import forbidden_marker_hits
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
COMPILED = "[EXEC] /system/bin/tcc returned code=0"
LOADED = "[EXEC] loading /tmp/ipc-copy"
CLEAN = "[PROCESS-RUN] VFS handles clean"
MEASUREMENTS = ("[IPC-GROUP]", "[IPC-LANE]", "[USER-RSS]", "[IO-PROFILE]")


def boot_name(case, profiled):
    return f"{case}-{'profiled' if profiled else 'plain'}"


def load_ipc_json(text):
    def unique_keys(items):
        data = dict(items)
        if len(data) != len(items):
            raise ValueError("duplicate key in IPC evidence")
        return data

    def finite_number(token):
        number = float(token)
        if not isfinite(number):
            raise ValueError("nonfinite number in IPC evidence")
        return number

    return json.loads(text, object_pairs_hook=unique_keys,
                      parse_float=finite_number, parse_constant=finite_number)


def contract(mode, size, clients, cpus, profiled):
    run = f"exec /tmp/ipc-copy group {mode} {size} {clients}"
    if profiled:
        run += " profile"
    required = [
        READY_MARKER, COMPILED, EXIT_MARKER, "[CLOCK] source=hpet",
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
                BUILD_COMMAND: [{"wait_marker": COMPILED, "timeout": 60}],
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


def records(lines, prefix, pattern):
    rows = []
    for line in lines:
        if line.startswith(prefix):
            match = re.fullmatch(pattern, line)
            if match is None:
                raise ValueError(f"malformed {prefix} record")
            rows.append(match)
    return rows


def measurement_scope(serial, success):
    lines = serial.splitlines()
    if lines.count(COMPILED) != 1:
        raise ValueError("missing or duplicate unwrapped IPC compile exit")
    lines = lines[lines.index(COMPILED):]
    # Kernel lifecycle and profile/RSS records use serial directly. Only the
    # benchmark's own [IPC-*] writes may be wrapped by the terminal stdout sink.
    spoofed = tuple(f"[STDOUT] {prefix}" for prefix in
                    ("[EXEC]", "[PROCESS-RUN] VFS handles", "[USER-RSS]", "[IO-PROFILE]"))
    if any(line.startswith(spoofed) for line in lines):
        raise ValueError("kernel IPC evidence appeared in the user stdout namespace")
    if [line for line in lines if line.startswith("[EXEC] ")] != [COMPILED, LOADED, EXIT_MARKER]:
        raise ValueError("unexpected IPC exec scope or missing unique unwrapped group exit")
    start, end = lines.index(LOADED), lines.index(EXIT_MARKER)
    if [line for line in lines[end + 1:] if line.startswith("[PROCESS-RUN] VFS handles")] != [CLEAN]:
        raise ValueError("missing or ambiguous VFS cleanup after IPC group exit")

    lines = [line.removeprefix("[STDOUT] ") if line.startswith("[STDOUT] [IPC-") else line
             for line in lines]
    if any(line.startswith(MEASUREMENTS) for line in lines[:start] + lines[end + 1:]):
        raise ValueError("unexpected IPC evidence outside the measured exec scope")
    measured = lines[start + 1:end]
    if [line for line in measured if line.startswith("[IPC-GROUP] mode")] != [success]:
        raise ValueError("missing, extra or mismatched IPC workload completion before group exit")
    complete = measured.index(success)
    if any(line.startswith(MEASUREMENTS) for line in measured[complete + 1:]):
        raise ValueError("unexpected IPC evidence after workload completion")
    return measured[:complete]


def verify(serial, metadata, mode, size, clients, cpus, profiled):
    guest = metadata["guest"]
    if any(type(guest.get(key)) is not int or guest[key] != cpus for key in (
        "requested_vcpus", "emulator_vcpus", "kernel_online_cpus", "dispatch_cpus",
    )):
        raise ValueError("guest CPU topology mismatch")
    if metadata["clock"]["guest_source"] != "hpet":
        raise ValueError("IPC contention sampled clock is not HPET")
    verdict = metadata["result"]
    if verdict["ok"] is not True or verdict["missing"] != [] or verdict["forbidden"] != []:
        raise ValueError("IPC metadata marker verdict failed")
    suite = contract(mode, size, clients, cpus, profiled)
    missing = [marker for marker in suite["required"] if marker not in serial]
    forbidden = forbidden_marker_hits(serial, suite["forbidden"])
    if missing or forbidden:
        raise ValueError(f"raw IPC marker contract failed: missing={missing}, forbidden={forbidden}")

    success = f"[IPC-GROUP] mode={mode} clients={clients} profile={int(profiled)} all checks passed"
    work = measurement_scope(serial, success)
    group = [tuple(map(int, row.groups())) for row in records(
        work, "[IPC-GROUP] trial", r"\[IPC-GROUP\] trial=(\d+) ns=(\d+)")]
    if [trial for trial, _ in group] != list(range(TRIALS)):
        raise ValueError("missing, extra or out-of-order group time samples")
    lanes = [tuple(map(int, row.groups())) for row in records(
        work, "[IPC-LANE]", r"\[IPC-LANE\] trial=(\d+) lane=(\d+) pid=(\d+) ns=(\d+) checksum=(\d+)")]
    if [(trial, lane) for trial, lane, *_ in lanes] != [
        (trial, lane) for trial in range(TRIALS) for lane in range(clients)
    ]:
        raise ValueError("missing, extra or out-of-order client time samples")
    pids = [row[2] for row in lanes[:clients]]
    if len(set(pids)) != clients or 0 in pids:
        raise ValueError("incorrect client PID set")
    checksums = CHECKSUMS(size)
    for trial, lane, pid, elapsed, checksum in lanes:
        if pid != pids[lane] or checksum != checksums[trial] or not 0 < elapsed <= group[trial][1]:
            raise ValueError(f"invalid client work or time in trial {trial} lane {lane}")
    rss = [snapshot(row[0]) for row in records(work, "[USER-RSS]", RSS_RECORD)]
    if (len(rss) != 2 * clients
            or any({row["pid"] for row in phase} != set(pids) for phase in (rss[:clients], rss[clients:]))):
        raise ValueError("missing, extra or mismatched per-client RSS snapshots")
    expected_borrowed = size // PAGE_BYTES if mode == "shared" else 0
    if (any(row["borrowed_pages"] != expected_borrowed for row in rss[:clients])
            or any(row["borrowed_pages"] != 0 for row in rss[clients:])):
        raise ValueError("unexpected live or retained closed shared mappings")
    expected = {"inbox", "inline_send", "inline_receive"}
    if mode == "fresh":
        expected |= {"shared_registry", "shared_create", "shared_map", "unmap", "attach_send", "attach_receive"}
    profile_rows = []
    if profiled:
        profile_lines = [line for line in work if line.startswith("[IO-PROFILE]")]
        profile_rows = profiles("\n".join(profile_lines), cpus, expected)
        for line in profile_lines:
            fields = [field.partition("=")[0] for field in line.split()[1:]]
            if len(fields) != len(set(fields)):
                raise ValueError("duplicate field in raw IPC profile")
        if len(profile_lines) != len(profile_rows) or any(row["irq_count"] < 0 for row in profile_rows):
            raise ValueError("malformed raw IPC profile evidence")
    order = [line.split(maxsplit=1)[0] for line in work if line.startswith(MEASUREMENTS)]
    trial_order = (["[IPC-LANE]"] * clients + ["[IPC-GROUP]"]) * TRIALS
    expected_order = (["[USER-RSS]"] * clients + trial_order + ["[IO-PROFILE]"] * len(profile_rows)
                      + ["[USER-RSS]"] * clients)
    if order != expected_order:
        raise ValueError("out-of-order IPC group, client, RSS or profile evidence")
    return {
        "group_ns": [elapsed for _, elapsed in group],
        "median_group_ns": median(elapsed for _, elapsed in group[1:]),
        "lane_rows": lanes,
        "rss": rss,
        "profiles": profile_rows,
    }


def boot_result(serial, metadata, case, profiled):
    mode, size, clients, cpus = CASES[case]
    return {"metadata": metadata, "mode": mode, "bytes": size, "clients": clients,
            **verify(serial, metadata, mode, size, clients, cpus, profiled)}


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
            name = boot_name(case, profiled)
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
            meta = load_ipc_json(meta_path.read_text())
            serial = (folder / "qemu-serial.full.log").read_text()
            result = boot_result(serial, meta, case, profiled)
            results[name] = result
            (output / "results.json").write_text(json.dumps(results, indent=2) + "\n")
            print(f"{name}: median {result['median_group_ns'] / 1e6:.2f} ms "
                  f"for {clients * ROUNDS} round trips", flush=True)


if __name__ == "__main__":
    main()
