#!/usr/bin/env python3
"""Check existing QEMU font lookup evidence; never build, pack, or boot."""

import argparse
import hashlib
import json
from pathlib import Path
import re

FIXTURE = Path(__file__).resolve().parent / "fixtures/p4-desktop/font_lookup"
MARKERS_SHA256 = "861e8be30111718dd3f66284338b66454f3490f214e709548aff447d3bbb18f9"
READY = "[TERM-007] Starting main loop"
NAMESPACE = "[P4-FONT-LOOKUP]"
SETUP = "exec /app/setup import-desktop /assets/p4-font-lookup/startup.toml"
GUI = "exec /app/gui_server"
SOURCE, PROBE = "p4_font_lookup_source", "p4_font_lookup_probe"
TRACE = re.compile(r"\[STDOUT\] \[XFR\] (?:rx pid=([1-9][0-9]*) kind=([A-Za-z]+) "
                   r"transfer=([0-9]+) captured=(?:true|false)|tx pid=([1-9][0-9]*) "
                   r"kind=([A-Za-z]+) transfer=([0-9]+) arg0=([0-9]+))")
MAX_INPUT_BYTES = 16 * 1024 * 1024


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def one(items, reason):
    require(len(items) == 1, reason)
    return items[0]


def exact(lines, text):
    return one([i for i, line in enumerate(lines) if line == text], f"expected one exact line: {text}")


def load_markers(path):
    data = read_input(path, 16384)
    require(hashlib.sha256(data).hexdigest() == MARKERS_SHA256, "fixture marker bytes differ")
    return json.loads(data)


def verify_trace(lines, marks):
    events = []
    for i, line in enumerate(lines):
        if "[XFR] rx " not in line and "[XFR] tx " not in line:
            continue
        match = TRACE.fullmatch(line)
        require(match is not None, "malformed or misattributed broker trace")
        if match[1]:
            events.append((i, "rx", int(match[1]), match[2], int(match[3]), None))
        else:
            events.append((i, "tx", int(match[4]), match[5], int(match[6]), int(match[7])))

    def select(direction, kind, pid=None):
        return [e for e in events if e[1] == direction and e[3] == kind and (pid is None or e[2] == pid)]

    present, source_ready, probe_ready, durable, denied, no_read, discovery, cleared, probe_exit, source_exit = marks
    pub = one(select("rx", "ClipboardOffer"), "expected one directory publication")
    source = pub[2]
    needed = one(select("tx", "RequestData", source), "expected one source data request")
    grant = one(select("rx", "Grant"), "expected one source directory grant")
    provided = one(select("rx", "ProvideData"), "expected one source directory payload")
    publication_id = needed[4]
    require(pub[4] == 0 < publication_id == grant[4] == provided[4] and grant[2] == provided[2] == source
            and max(*present, source_ready, probe_ready) < pub[0] < needed[0] < grant[0] < provided[0] < durable,
            "publication does not bind source, one directory grant and positive custody id")

    reads = select("rx", "ClipboardRead")
    require(len(reads) == 2 and reads[0][2] == reads[1][2] != source and reads[0][4] == reads[1][4] == 0,
            "expected denied and focused reads from the same distinct receiver")
    negative, focused = reads
    probe = negative[2]
    changed = select("tx", "ClipboardChanged", probe)
    nonempty = one([e for e in changed if e[4] != 0], "expected one nonempty snapshot to probe")
    require(nonempty[4] == publication_id and nonempty[5] == 0
            and provided[0] < nonempty[0] < negative[0] < denied < focused[0]
            and durable < focused[0], "broker snapshot and focus-negative/positive reads not in order")
    # The early Denied reply is not emitted by the broker trace. The fixture
    # checks the correlated request status and absent offer/payload itself.
    delivered = [e for e in events if e[1:3] == ("tx", probe) and e[3] in ("Offer", "Data", "Finished")]
    require([e[3] for e in delivered] == ["Offer", "Data", "Finished"],
            "unexpected or missing broker delivery (unfocused read must have none)")
    offer, data, finished = delivered
    transfer_id = offer[4]
    received = one(select("rx", "GrantReceived"), "expected one directory grant acknowledgement")
    complete = one(select("rx", "Complete"), "expected one completed focused read")
    require(transfer_id != publication_id and transfer_id > 0
            and all(e[2] == probe and e[4] == transfer_id for e in (data, received, complete, finished))
            and offer[5] == data[5] == finished[5] == 0
            and focused[0] < offer[0] < data[0] < received[0] < no_read < discovery < complete[0] < finished[0],
            "focused read lacks the correlated grant, denial/checks, or successful completion")

    clear = one(select("rx", "ClipboardClear"), "expected one explicit clipboard clear")
    empty = one([e for e in changed if e[4] == 0 and e[0] > clear[0]], "no single clear notice to probe")
    require(clear[2] == probe and clear[4] == empty[5] == 0
            and finished[0] < clear[0] < empty[0] < cleared < probe_exit < source_exit,
            "snapshot clear or client exit is out of order")
    require(not select("rx", "FileMove"), "read-only fixture entered the Move protocol")
    reaps = [(i, m) for i, line in enumerate(lines) if (m := re.fullmatch(
        r"\[STDOUT\] gui_server: reaped client pid=([1-9][0-9]*) clients=([0-9]+) \(spawn slot freed\)", line))]
    require(len(reaps) == 2 and [(int(m[1]), int(m[2])) for _, m in reaps] == [(probe, 1), (source, 0)]
            and probe_exit < reaps[0][0] < source_exit < reaps[1][0], "expected both exact fixture clients reaped")
    return {"source_pid": source, "probe_pid": probe, "publication": publication_id, "read_transfer": transfer_id}


def verify(serial, result, contract):
    require(result["ok"] is True and result["booted"] is True and result["markers_checked"] is True
            and type(result["exit_code"]) is int and result["exit_code"] == 0
            and result["missing_markers"] == result["forbidden_hits"] == [], "QEMU result or marker budget failed")
    require(result["full_serial_len"] == len(serial), "raw serial/result length mismatch")
    commands = result["commands"]
    require(tuple(c["command"] for c in commands) == (SETUP, GUI) == tuple(contract["run"]["cmd"])
            and all(c["timed_out"] is False for c in commands), "wrong or incomplete setup and GUI commands")
    readiness = [line for line in serial.splitlines() if READY in line]
    require(len(readiness) == 1 and readiness[0] in (READY, f"root@dunit:~# {READY}"), "invalid Terminal readiness")
    for rule in contract["forbidden"]:
        start = 0 if isinstance(rule, str) else serial.index(rule["after"])
        marker = rule if isinstance(rule, str) else rule["marker"]
        require(marker not in serial[start:], f"forbidden serial marker: {marker}")
    require("[PROCESS-RUN] VFS handles leaked" not in serial, "foreground VFS reported leaked handles")
    setup, gui = (c["serial_output"] for c in commands)
    require(setup and gui and serial.count(setup) == serial.count(gui) == 1, "command scope differs from raw serial")
    setup_at, gui_at = serial.index(setup), serial.index(gui)
    require(serial.index(READY) < setup_at and setup_at + len(setup) <= gui_at, "command scopes overlap or are out of order")
    setup_lines = setup.splitlines()
    require(exact(setup_lines, "[EXEC] loading /app/setup") < exact(setup_lines, "[STDOUT] setup: full desktop applied")
            < exact(setup_lines, "[EXEC] /app/setup returned code=0")
            < exact(setup_lines, "[PROCESS-RUN] VFS handles clean"), "setup did not apply the desktop cleanly")
    gui_lines = gui.splitlines()
    required = contract["required"][1:]
    present = [exact(gui_lines, "[STDOUT] " + text) for text in required[:2]]
    marks = [exact(gui_lines, "[STDOUT] " + text) for text in required[2:]]
    require(exact(gui_lines, "[EXEC] loading /app/gui_server") < min(*present, *marks), "witness outside GUI exec")
    expected = ["[STDOUT] " + text for text in required if text.startswith(NAMESPACE)]
    actual = [line for line in serial.splitlines() if NAMESPACE in line]
    require(sorted(actual) == sorted(expected), "extra or misattributed font lookup witness")
    return verify_trace(gui_lines, (present, *marks))


def read_input(path, limit=MAX_INPUT_BYTES):
    require(path.is_file() and path.stat().st_size <= limit, "expected bounded regular evidence file")
    with path.open("rb") as stream:
        data = stream.read(limit + 1)
    require(len(data) <= limit, "evidence exceeded input bounds")
    return data


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--serial", type=Path, required=True)
    parser.add_argument("--result", type=Path, required=True)
    parser.add_argument("--markers", type=Path, default=FIXTURE / "markers.json")
    args = parser.parse_args()
    try:
        proof = verify(read_input(args.serial).decode(), json.loads(read_input(args.result)), load_markers(args.markers))
    except (OSError, ValueError, TypeError, KeyError) as error:
        parser.exit(1, f"[P4-FONT-LOOKUP] rejected evidence: {error}\n")
    print(json.dumps(proof, sort_keys=True))


if __name__ == "__main__":
    main()
