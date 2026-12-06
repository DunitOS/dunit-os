#!/usr/bin/env python3
"""Measure equivalent inline IPC and shared-buffer round trips in QEMU."""

import argparse
import json
from pathlib import Path
import re
from statistics import median
import subprocess
import sys

from rss_probe import snapshot

ROOT = Path(__file__).resolve().parents[1]
PAGE_BYTES = 4096
CHUNK_BYTES = 256
MATRIX_PAYLOADS = (256, 1024, PAGE_BYTES)
MATRIX_MODES = ("inline", "shared", "remap", "fresh")
MULTIPAGE_PAYLOADS = (16 * 1024, 64 * 1024)
ROUNDS = 256
TRIALS = 6
BUILD_COMMAND = "exec /system/bin/tcc /assets/tcc/performance_ipc_copy.c -o /tmp/ipc-copy"
EXIT_MARKER = "[EXEC] /tmp/ipc-copy returned code=0"
READY_MARKER = "[TERM-007] Starting main loop"


def copy_totals(mode, payload=PAGE_BYTES):
    transfers = 2 * TRIALS * ROUNDS
    if mode == "fresh":
        return (0, 0, 0, 0)  # Attached IPC is outside the ordinary copy counters.
    if mode == "inline":
        chunks = (payload + CHUNK_BYTES - 1) // CHUNK_BYTES
        return (transfers * chunks, transfers * payload) * 2
    return (transfers, transfers * 4) * 2


def copy_marker(totals):
    sent, from_user, received, to_user = totals
    return (f"[IPC-COPY] from_user_messages={sent} from_user_bytes={from_user} "
            f"to_user_messages={received} to_user_bytes={to_user}")


def contract(mode, profiled, payload=PAGE_BYTES):
    run = f"exec /tmp/ipc-copy {mode}"
    if payload != PAGE_BYTES:
        run += f" {payload}"
    if profiled:
        run += " profile"
    compiled = "[EXEC] /system/bin/tcc returned code=0"
    required = [
        READY_MARKER, compiled, EXIT_MARKER, "[PROCESS-RUN] VFS handles clean",
        f"[IPC-COPY-BENCH] mode={mode} profile={int(profiled)} all checks passed",
    ]
    forbidden = [
        "[PANIC]", "[IPC-COPY-BENCH] FAIL", "[PROCESS-RUN] VFS handles leaked",
        {"marker": "[USER-FAULT]", "after": READY_MARKER},
    ]
    if profiled:
        required.append(copy_marker(copy_totals(mode, payload)))
    else:
        forbidden.append("[IPC-COPY]")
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


def expected_checksums(payload=PAGE_BYTES):
    mask = (1 << 32) - 1
    return [
        sum(((sequence * 2654435761 + i * 17) & mask) ^ 0xa5a5a5a5
            for sequence in range(trial * ROUNDS, (trial + 1) * ROUNDS)
            for i in range(payload // 4))
        for trial in range(TRIALS)
    ]


def verify(serial, mode, profiled, checksums, payload=PAGE_BYTES):
    trials = [json.loads(record) for record in re.findall(r"\[IPC-COPY-BENCH\] (\{[^\n]+\})", serial)]
    if [trial["trial"] for trial in trials] != list(range(TRIALS)):
        raise ValueError("expected a warmup and five ordered trials")
    for trial, checksum in zip(trials, checksums, strict=True):
        if (trial["rounds"], trial["bytes"], trial["checksum"]) != (ROUNDS, 2 * ROUNDS * payload, checksum):
            raise ValueError("IPC work or checksum mismatch")
        if trial["ns"] <= 0:
            raise ValueError("invalid trial elapsed time")
    copies = re.findall(r"\[IPC-COPY\][^\r\n]*", serial)
    totals = copy_totals(mode, payload) if profiled else None
    if copies != ([copy_marker(totals)] if totals is not None else []):
        raise ValueError("IPC payload copy counters do not match the workload")
    result = {
        "transport": mode,
        "payload_bytes": payload,
        "profiled": profiled,
        "trials": trials,
        "median_round_trip_ns": median(trial["ns"] / ROUNDS for trial in trials[1:]),
        "copy_bytes_from_user": totals[1] if totals else None,
        "copy_bytes_to_user": totals[3] if totals else None,
    }
    if payload > PAGE_BYTES:
        if profiled:
            # Reporting the copy counters also samples the parent before
            # close_channel. The fixture takes a second sample after cleanup.
            _, _, rss = serial.partition("[USER-RSS]")
            before_record, marker, after_record = rss.partition("[USER-RSS]")
            before = snapshot("[USER-RSS]" + before_record)
            released = snapshot(marker + after_record)
            expected_borrowed = payload // PAGE_BYTES if mode == "shared" else 0
            if before["pid"] != released["pid"] or before["borrowed_pages"] != expected_borrowed:
                raise ValueError("unexpected parent mappings before IPC cleanup")
            result["rss_before_cleanup"] = before
        else:
            released = snapshot(serial)
        if released["borrowed_pages"] != 0:
            raise ValueError("shared mappings remain resident after IPC cleanup")
        result["rss_after_cleanup"] = released
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--iso", type=Path, help="reuse a terminal smoke ISO containing the fixture")
    parser.add_argument("--accel", choices=("tcg", "kvm"), default="tcg")
    parser.add_argument("--cpus", type=int, default=4)
    matrix = parser.add_mutually_exclusive_group()
    matrix.add_argument("--mapping-matrix", action="store_true",
                        help="compare reusable, remapped and fresh pages against inline IPC")
    matrix.add_argument("--multipage", action="store_true", help="compare 16 KiB and 64 KiB transfers")
    parser.add_argument("--profile", action="store_true", help="enable copy counters in the selected payload matrix")
    parser.add_argument("--output", type=Path)
    args = parser.parse_args()
    if args.profile and not (args.mapping_matrix or args.multipage):
        parser.error("--profile requires --mapping-matrix or --multipage")
    iso = args.iso.resolve() if args.iso else None
    if args.mapping_matrix or args.multipage:
        payloads = MULTIPAGE_PAYLOADS if args.multipage else MATRIX_PAYLOADS
        name = "op8-ipc-multipage" if args.multipage else "op8-ipc-mapping"
        if args.profile:
            name += "-profiled"
        cases = [(f"{mode}-{payload}", mode, args.profile, payload)
                 for payload in payloads for mode in MATRIX_MODES
                 if mode != "inline" or payload <= MULTIPAGE_PAYLOADS[0]]
    else:
        name = "op8-ipc"
        payloads = (PAGE_BYTES,)
        cases = [(f"{mode}-{'profiled' if profiled else 'plain'}", mode, profiled, PAGE_BYTES)
                 for profiled in (False, True) for mode in ("inline", "shared")]
    output = (args.output or ROOT / "build/performance" / name).resolve()
    checksums = {payload: expected_checksums(payload) for payload in payloads}
    results = {}
    for label, mode, profiled, payload in cases:
        folder = output / label
        folder.mkdir(parents=True, exist_ok=True)
        markers = folder / "markers.json"
        markers.write_text(json.dumps(contract(mode, profiled, payload), indent=2) + "\n")
        metadata = folder / "metadata.json"
        source = ["--iso", str(iso)] if iso is not None else ["--build"]
        subprocess.run([
            sys.executable, str(ROOT / "tools/qemu_test.py"), *source,
            "--markers-file", str(markers), "--workdir", str(folder),
            "--performance-record", str(metadata), "--qmp-transport", "stdio",
            "--accel", args.accel, "--cpus", str(args.cpus), "--boot-timeout", "120",
            "--cmd-timeout", "180", "--timeout", "360",
        ], cwd=ROOT, check=True)
        if iso is None:
            iso = ROOT / "build/microkernel.iso"
        serial = (folder / "qemu-serial.full.log").read_text()
        result = verify(serial, mode, profiled, checksums[payload], payload)
        result["metadata"] = json.loads(metadata.read_text())
        results[label] = result
    (output / "results.json").write_text(json.dumps(results, indent=2) + "\n")


if __name__ == "__main__":
    main()
