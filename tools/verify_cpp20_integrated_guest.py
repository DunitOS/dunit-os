#!/usr/bin/env python3
"""Read-only scope replay for the pinned C++ integrated guest manifest.

This does not verify ISO contents or independently recover IPC payload bytes.
The native executable must check those and must only then emit its witness.
"""

import argparse
import hashlib
import json
from pathlib import Path
import re

MARKER_SHA256 = "c42faee1d348819bad5083b6c9cb722f80f8c628aa23b4fe1bb54567ff8eb4fb"
READY = "[TERM-007] Starting main loop"
CLEAN = "[PROCESS-RUN] VFS handles clean"
MODES = {
    "static": ("CUAVRBTJSD", "static archive, TLS, POSIX and runtime passed"),
    "pie": ("CUAVRBTJXD", "PIE plugin, TLS, POSIX and runtime passed"),
}
PID = r"[1-9][0-9]{0,9}"


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def one(text, expression, name):
    hits = list(re.finditer(r"^" + expression + r"\r?$", text, re.MULTILINE))
    require(len(hits) == 1, f"expected one exact raw line: {name}")
    return hits[0]


def line(text, value):
    return one(text, re.escape(value), value)


def check_scope(raw, scope, start, mode):
    path = f"/app/cpp20_integrated_{mode}"
    trace, success = MODES[mode]
    load = line(scope, f"[EXEC] loading {path}")
    claim = one(scope, re.escape(f"[STDOUT] [SDK-INTEGRATED] {mode} parent=") +
                    rf"({PID}) child=({PID}) trace={trace}", f"{mode} PID and trace witness")
    parent, child = (int(claim[i]) for i in (1, 2))
    require(parent != child and max(parent, child) <= 0xFFFF_FFFF,
            f"{mode} invalid parent/child PID")
    child_exit = line(scope, f"[PROCESS-RUN] exited pid={child} code=0")
    waited = line(scope, f"[WAIT] pid={child} kind=0 code=0")
    passed = line(scope, f"[STDOUT] [SDK-INTEGRATED] {success}")
    parent_exit = line(scope, f"[PROCESS-RUN] exited pid={parent} code=0")
    end = line(scope, f"[EXEC] {path} returned code=0")
    clean = line(scope, CLEAN)
    ordered = (load, child_exit, waited, claim, passed, parent_exit, end, clean)
    require(all(a.end() < b.start() for a, b in zip(ordered, ordered[1:])),
            f"{mode} foreground load, exact child exit/wait, fixture and parent/VFS out of order")
    for match in ordered[:-1]:
        record = match[0].removesuffix("\r")
        require(line(raw, record).start() == start + match.start(), f"out-of-scope raw record: {record}")
    # Reject contradictory additional child/parent statuses even if a success
    # record also exists. Thread exits do not produce PROCESS-RUN records.
    exits = re.findall(r"(?m)^\[PROCESS-RUN\] exited pid=(\d+) code=(-?\d+)\r?$", scope)
    waits = re.findall(r"(?m)^\[WAIT\] pid=(\d+) kind=(\d+) code=(-?\d+)\r?$", scope)
    require(exits == [(str(child), "0"), (str(parent), "0")] and waits == [(str(child), "0", "0")],
            f"{mode} unexpected process exit or wait record")
    for pid in (parent, child):
        records = re.findall(rf"(?m)^\[PROCESS-RUN\] exited pid={pid} code=(-?\d+)\r?$", raw)
        status = re.findall(rf"(?m)^\[WAIT\] pid={pid} kind=(\d+) code=(-?\d+)\r?$", raw)
        require(records == ["0"] and status == ([("0", "0")] if pid == child else []),
                f"{mode} contradictory raw exit/wait status for PID {pid}")
    require(scope.count("[SDK-INTEGRATED]") == 2, f"{mode} unexpected extra fixture output")
    return {"parent": parent, "child": child, "trace": trace}


def verify(manifest, result_file, raw_file):
    contents = manifest.read_bytes()
    require(hashlib.sha256(contents).hexdigest() == MARKER_SHA256, "manifest identity changed")
    spec = json.loads(contents)
    result = json.loads(result_file.read_bytes())
    require(result["ok"] is True and result["booted"] is True and result["markers_checked"] is True and
            type(result["exit_code"]) is int and result["exit_code"] == 0 and
            result["missing_markers"] == [] and result["forbidden_hits"] == [],
            "QEMU harness did not finish its original strict marker budget")
    raw = raw_file.read_bytes().decode("utf-8")
    require(len(raw) == result["full_serial_len"], "raw serial/result length mismatch")
    # The kernel marker may follow the stock prompt on that same line.
    # It cannot have any other prefix or suffix, even if the harness
    # substring check marked that boot as ready.
    ready_record = one(raw, r"(?:root@dunit:~# )?" + re.escape(READY), "native Terminal ready")
    require(raw.count(READY) == 1, "duplicate or embedded native Terminal ready")
    ready = ready_record.end()
    for value in spec["required"]:
        require(value in raw, f"missing required raw event: {value}")
    for rule in spec["forbidden"]:
        if isinstance(rule, str):
            require(rule not in raw, f"forbidden raw event: {rule}")
        else:
            require(rule["after"] == READY and rule["marker"] not in raw[ready:], "post-ready raw fault")
    commands = result["commands"]
    require([entry["command"] for entry in commands] == spec["run"]["cmd"], "wrong command scope/order")
    modes = {}
    end = ready
    for mode, entry in zip(MODES, commands, strict=True):
        scope = entry["serial_output"]
        require(entry["timed_out"] is False and isinstance(scope, str) and scope, "command idle/timeout")
        start = raw.find(scope)
        require(start >= end and raw.find(scope, start + 1) == -1, "missing, coalesced or duplicate command scope")
        modes[mode] = check_scope(raw, scope, start, mode)
        end = start + len(scope)
    require(raw.count("[SDK-INTEGRATED]") == 4, "unscoped fixture evidence")
    require(len({value for mode in modes.values() for value in (mode["parent"], mode["child"])}) == 4,
            "fixture PIDs reused between ordered modes")
    return modes


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--manifest", type=Path, required=True)
    parser.add_argument("--result", type=Path, required=True)
    parser.add_argument("--serial", type=Path, required=True)
    args = parser.parse_args()
    try:
        accepted = verify(args.manifest, args.result, args.serial)
    except (OSError, ValueError, KeyError, TypeError) as failure:
        parser.exit(1, f"integrated guest evidence rejected: {failure}\n")
    print(json.dumps(accepted, sort_keys=True))


if __name__ == "__main__":
    main()
