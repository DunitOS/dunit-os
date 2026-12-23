#!/usr/bin/env python3
"""Check exact raw standalone guard evidence. Does not verify packed ELF bytes."""

import argparse
import hashlib
import json
from pathlib import Path
import re

MANIFEST_SHA256 = "23b2a39fe9b0e6bd59c21d2a18fa735a7ca75300e30d053a87bcfb9fdab5ca8d"
MODES = ("static", "pie")
READY = "[TERM-007] Starting main loop"
CLEAN = "[PROCESS-RUN] VFS handles clean"
ABORT = ("[STDERR] __cxa_guard_acquire detected recursive initialization: "
         "do you have a function-local static variable whose initialization depends on that function?")
ID = r"[1-9][0-9]{0,9}"
STATUS = re.compile(r"^\[(?:WAIT|PROCESS-RUN)\] (?:exited )?pid=([0-9]+)\b")


def need(condition, reason):
    if not condition:
        raise ValueError(reason)


def match_one(lines, pattern, label):
    matches = [(index, match) for index, record in enumerate(lines)
               if (match := re.fullmatch(pattern, record))]
    need(len(matches) == 1, f"expected one exact raw line: {label}")
    return matches[0]


def exact(lines, line):
    return match_one(lines, re.escape(line), line)[0]


def records(text):
    return [line.removesuffix("\r") for line in text.split("\n")]


def ordered(*indices):
    return all(a < b for a, b in zip(indices, indices[1:]))


def check_scope(scope, raw, mode):
    path = f"/app/cpp20_guard_{mode}"
    start = exact(scope, f"[EXEC] loading {path}")
    positive, ids = match_one(
        scope, re.escape(f"[STDOUT] [CPP-GUARD] positive mode={mode} ") +
        rf"parent=({ID}) main_tid=({ID}) owner=({ID}) contender=({ID}) "
        r"init=1 readers=2 payload=5971e3ac", f"{mode} positive",
    )
    parent, main_tid, owner, contender = map(int, ids.groups())
    armed, ids = match_one(
        scope, re.escape(f"[STDOUT] [CPP-GUARD] armed mode={mode} ") +
        rf"parent=({parent}) child=({ID}) tid=({ID})", f"{mode} same-thread armed child",
    )
    _, child, child_tid = map(int, ids.groups())
    all_ids = {parent, main_tid, owner, contender, child, child_tid}
    need(max(all_ids) <= 0x7fff_ffff and owner != contender and
         {parent, main_tid}.isdisjoint({owner, contender, child, child_tid}) and
         {owner, contender}.isdisjoint({child, child_tid}), f"{mode} invalid or reused task identities")

    thread_lines = []
    for tid in (owner, contender):
        ready = exact(scope, f"[THREAD] ready tid={tid} pid={parent}")
        exited = exact(scope, f"[THREAD] exited tid={tid} pid={parent} code=0")
        joined = exact(scope, f"[THREAD] joined tid={tid} kind=0 code=0")
        need(ordered(start, ready, exited, joined, positive), f"{mode} worker lifetime/order")
        thread_lines.extend((ready, exited, joined))
    # Joining owner first is explicit; worker scheduling/exit order is not.
    need(thread_lines[2] < thread_lines[5], f"{mode} swapped join records")
    need({i for i, record in enumerate(scope) if record.startswith("[THREAD] ")} == set(thread_lines),
         f"{mode} unexpected, duplicate or corrupted kernel thread evidence")
    need(max(thread_lines[0], thread_lines[3]) < min(thread_lines[1], thread_lines[4]),
         f"{mode} both worker entities were not live before either exited")

    abort = exact(scope, ABORT)
    waited = exact(scope, f"[WAIT] pid={child} kind=6 code=-6")
    passed = exact(scope, f"[STDOUT] [CPP-GUARD] passed mode={mode} parent={parent} child={child} posix_sig=6")
    exit_parent = exact(scope, f"[PROCESS-RUN] exited pid={parent} code=0")
    end = exact(scope, f"[EXEC] {path} returned code=0")
    clean = exact(scope, CLEAN)
    need(ordered(start, positive, armed, abort, waited, passed, exit_parent, end, clean),
         f"{mode} pending/armed/abort/same-child wait/parent lifecycle out of order")
    need(sum("[CPP-GUARD]" in record for record in scope) == 3 and
         sum("__cxa_guard_" in record for record in scope) == 1, f"{mode} extra guard claims or diagnostics")
    need([index for index, record in enumerate(scope) if record.startswith(("[WAIT] ", "[PROCESS-RUN] exited "))]
         == [waited, exit_parent], f"{mode} extra or wrong raw exit/wait status")
    for record in [scope[index] for index in (start, positive, armed, waited, passed, exit_parent, end, *thread_lines)]:
        exact(raw, record)
    pid_status = [line for line in raw if (match := STATUS.match(line)) and int(match[1]) in (parent, child)]
    need(pid_status == [scope[waited], scope[exit_parent]], f"{mode} contradictory or out-of-scope PID status")
    worker_line = re.compile(r"^\[THREAD\] (?:ready|exited|joined) tid=([0-9]+)\b")
    worker_status = [line for line in raw if (match := worker_line.match(line))
                     and int(match[1]) in (owner, contender)]
    need(worker_status == [scope[index] for index in sorted(thread_lines)],
         f"{mode} contradictory or out-of-scope worker status")
    return {"parent": parent, "main_tid": main_tid, "workers": [owner, contender],
            "recursion_pid": child, "recursion_tid": child_tid, "payload": "5971e3ac",
            "initializer_count": 1, "readers": 2, "native_wait": [6, -6], "posix_wait_signal": 6}, all_ids


def verify(manifest, result_file, serial_file):
    manifest_bytes = manifest.read_bytes()
    need(hashlib.sha256(manifest_bytes).hexdigest() == MANIFEST_SHA256, "wrong marker manifest identity")
    spec = json.loads(manifest_bytes)
    result = json.loads(result_file.read_bytes())
    need(result.get("ok") is True and result.get("booted") is True and
         result.get("markers_checked") is True and type(result.get("exit_code")) is int and
         result["exit_code"] == 0 and result.get("missing_markers") == [] and result.get("forbidden_hits") == [],
         "harness did not pass all original mandatory marker checks")
    raw_bytes = serial_file.read_bytes()
    raw = raw_bytes.decode("utf-8")
    need(len(raw) == result.get("full_serial_len"), "full raw serial length does not match harness")
    raw_lines = records(raw)
    match_one(raw_lines, r"(?:root@dunit:~# )?" + re.escape(READY), READY)
    need(raw.count(READY) == 1, "duplicated or embedded ready record")
    after_ready = raw.index(READY) + len(READY)
    for value in spec["required"]:
        need(value in raw, f"missing raw event {value}")
    for rule in spec["forbidden"]:
        if isinstance(rule, str):
            need(rule not in raw, f"forbidden raw event {rule}")
        else:
            need(rule["after"] == READY and rule["marker"] not in raw[after_ready:], "post-ready raw fault")
    need(raw.count("[CPP-GUARD]") == 6 and raw.count("__cxa_guard_") == 2 and
         raw_lines.count(ABORT) == 2, "extra guard evidence or missing exact recursion diagnostics")
    commands = result["commands"]
    need([entry["command"] for entry in commands] == spec["run"]["cmd"], "wrong command order or scope")
    outcomes, seen_ids = {}, set()
    end = after_ready
    for mode, entry in zip(MODES, commands, strict=True):
        scope = entry["serial_output"]
        need(entry["timed_out"] is False and isinstance(scope, str) and scope, "command timeout or missing raw window")
        start = raw.find(scope)
        need(start >= end and raw.find(scope, start + 1) == -1, "overlapping, duplicated, or synthetic command scope")
        outcomes[mode], ids = check_scope(records(scope), raw_lines, mode)
        need(seen_ids.isdisjoint(ids), "task IDs reused across the two modes")
        seen_ids.update(ids)
        end = start + len(scope)
    return {"scope": "standalone native guard only; internal contention wait not measured",
            "serial_sha256": hashlib.sha256(raw_bytes).hexdigest(), "modes": outcomes}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--manifest", type=Path, required=True)
    parser.add_argument("--result", type=Path, required=True)
    parser.add_argument("--serial", type=Path, required=True)
    args = parser.parse_args()
    try:
        accepted = verify(args.manifest, args.result, args.serial)
    except (OSError, ValueError, KeyError, TypeError, AttributeError) as error:
        parser.exit(1, f"native guard witness evidence rejected: {error}\n")
    print(json.dumps(accepted, sort_keys=True))


if __name__ == "__main__":
    main()
