#!/usr/bin/env python3
"""Verify an existing wrapped-shaping Terminal serial contract; do not boot a VM."""

import argparse
import json
from pathlib import Path
import re

APP = "/app/p4_text_shaping_wrap_smoke"
START = f"[EXEC] loading {APP}"
EXIT = f"[EXEC] {APP} returned code=0"
CLEAN = "[PROCESS-RUN] VFS handles clean"
READY = "[TERM-007] Starting main loop"
NAMESPACE = "[P4-TEXT-WRAP]"
PID_EXIT = re.compile(r"\[PROCESS-RUN\] exited pid=[1-9][0-9]* code=0")
MARKERS = Path(__file__).resolve().parents[1] / "sdk-kits/text-shaping/fixtures/wrapped-markers.json"
MAX_SERIAL_BYTES = 16 * 1024 * 1024


def witnesses(contract):
    required = contract["required"]
    if (contract["run"]["cmd"] != [f"exec {APP}"] or len(required) != 6
            or required[0] != READY or required[-1] != EXIT
            or len(set(required)) != len(required)
            or any(not item.startswith(NAMESPACE + " ") or "\n" in item or "\r" in item
                   for item in required[1:-1])):
        raise ValueError("unexpected wrapped-shaping marker contract")
    return [f"[STDOUT] {item}" for item in required[1:-1]]


def verify(serial, contract):
    lines = serial.splitlines()
    proofs = witnesses(contract)
    ready = [i for i, line in enumerate(lines) if READY in line]
    if len(ready) != 1 or lines[ready[0]] not in (READY, f"root@dunit:~# {READY}"):
        raise ValueError("missing, wrapped or repeated Terminal readiness")
    if "[PANIC]" in serial or any("[USER-FAULT]" in line for line in lines[ready[0]:]):
        raise ValueError("panic or post-ready user fault")
    executions = [(i, line) for i, line in enumerate(lines) if line.startswith("[EXEC] ")]
    foreground = [(i, line) for i, line in executions if i > ready[0]]
    if [line for _, line in foreground] != [START, EXIT]:
        raise ValueError("expected one attributed wrapped-shaping exec and exit zero")
    start, end = (i for i, _ in foreground)
    reports = [(i, line) for i, line in enumerate(lines) if NAMESPACE in line]
    if [line for _, line in reports] != proofs or any(not start < i < end for i, _ in reports):
        raise ValueError("missing, repeated, misattributed or reordered wrapped-shaping witness")
    process = [(i, line) for i, line in enumerate(lines[start + 1:end], start + 1)
               if line.startswith("[PROCESS-RUN] exited ")]
    if len(process) != 1 or not PID_EXIT.fullmatch(process[0][1]) or process[0][0] <= reports[-1][0]:
        raise ValueError("expected one attributed process exit zero after its witnesses")
    cleanup = [(i, line) for i, line in enumerate(lines) if i > start and line.startswith("[PROCESS-RUN] VFS handles ")]
    if len(cleanup) != 1 or cleanup[0][1] != CLEAN or cleanup[0][0] <= end:
        raise ValueError("expected one clean VFS record after the wrapped-shaping exit")
    return len(proofs)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("serial", type=Path, help="tools/qemu_test.py qemu-serial.full.log")
    args = parser.parse_args()
    try:
        if not args.serial.is_file() or args.serial.stat().st_size > MAX_SERIAL_BYTES:
            raise ValueError("expected a bounded regular serial log")
        with args.serial.open("rb") as stream:
            serial = stream.read(MAX_SERIAL_BYTES + 1)
        if len(serial) > MAX_SERIAL_BYTES:
            raise ValueError("serial log exceeds the input limit")
        count = verify(serial.decode(), json.loads(MARKERS.read_text()))
    except (OSError, ValueError, TypeError, KeyError) as error:
        parser.exit(1, f"[P4-TEXT-WRAP] rejected serial: {error}\n")
    print(f"[P4-TEXT-WRAP] verified {count} ordered foreground witnesses, exit 0 and clean VFS")


if __name__ == "__main__":
    main()
