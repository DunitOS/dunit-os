#!/usr/bin/env python3
"""Verify the frozen typed-clipboard native QMP result and its raw serial scopes."""

import argparse
import hashlib
import json
from pathlib import Path
import re

MARKERS = "fec9ba9689741271e42979412236a09e8bc53a8c0136b85f8f25afb0e40e5d46"
PORTS = ("p4_rust_typed_files", "p4_cxx_typed_files")
COMMANDS = ("exec /app/setup import-desktop /assets/p4-typed-files/startup.toml", "exec /app/gui_server")
SETUP_LOAD = "[EXEC] loading /app/setup"
SETUP_APPLIED = "[STDOUT] setup: full desktop applied"
SETUP_EXIT = "[EXEC] /app/setup returned code=0"
VFS_CLEAN = "[PROCESS-RUN] VFS handles clean"
GUI_LOAD = "[EXEC] loading /app/gui_server"
GUI_EVIDENCE = ("[GUI-PRESENT]", "[GUI-EXIT]", "[P4TYPED]", "[XFR]", "gui_server:")
SETUP_WAITS = [{"wait_marker": line, "timeout": 30} for line in (SETUP_APPLIED, SETUP_EXIT, VFS_CLEAN)]
READY = re.compile(r"(?m)^(?:root@dunit:~# )?\[TERM-007\] Starting main loop\r?$")
PID = r"[1-9][0-9]{0,9}"
STATUS = r"-?[0-9]{1,10}"
RENAME = "[P4TYPED] source renamed and path replaced after durable offer"
URI = "[P4TYPED] C++ exact URI bytes, no file grant"
CANCEL = "[P4TYPED] C++ read finished Cancelled and explicitly closed token rejects read"
ORIGINAL = "[P4TYPED] C++ read original inode bytes; read-only grant cannot offer move"
PUBLISHED = "[P4TYPED] C++ granted copy durable after explicit token close"
DENIED = "[P4TYPED] unfocused Rust clipboard read denied by broker"
ROUND_TRIP = "[P4TYPED] Rust round trip read exact original through attenuated grant"
CLEARED = "[P4TYPED] broker cleared copied snapshot after local closes"
EXITS = tuple(f"[GUI-EXIT] app={n} kind=0 code=0" for n in PORTS)
TRACE = re.compile(r"(?m)^(?:\[STDOUT\] )?\[XFR\] (rx|tx) pid=([1-9][0-9]*) "
                   r"kind=([A-Za-z]+) transfer=([0-9]+) (?:captured=(?:true|false)|arg0=([0-9]+))\r?$")


def require(ok, why):
    if not ok:
        raise ValueError(why)



def locked_markers(file):
    txt = file.read_bytes()
    require(hashlib.sha256(txt).hexdigest() == MARKERS, "original QMP marker/action bytes changed")
    m = json.loads(txt)
    run = m["run"]
    actions = run["command_actions"]
    require(tuple(run["cmd"]) == COMMANDS and run["config"] == "limine_sdk_terminal.conf"
            and list(actions) == list(COMMANDS) and actions[COMMANDS[0]] == SETUP_WAITS
            and len(actions[COMMANDS[1]]) == 62, "wrong or incomplete Setup/GUI action contract")
    return m


def exact_record(text, regex, why):
    hits = list(re.finditer(regex, text))
    require(len(hits) == 1, f"expected one exact raw record: {why}")
    return hits[0]


def raw_line(text, marker):
    return exact_record(text, r"(?m)^" + re.escape(marker) + r"\r?$", marker)


def scope_position(serial, scope):
    start = serial.find(scope) if scope else -1
    require(start >= 0 and serial.find(scope, start + 1) < 0,
            "command scope must be nonempty and unique in the raw serial")
    return start, start + len(scope)


def check_setup(serial, setup, gui):
    first, end = scope_position(serial, setup)
    second, _ = scope_position(serial, gui)
    ready = exact_record(serial, READY, "stock Terminal ready")
    require(ready.end() <= first and end <= second, "raw command scopes overlap or are out of order")
    load = raw_line(setup, SETUP_LOAD)
    applied = raw_line(setup, SETUP_APPLIED)
    process = exact_record(setup, rf"(?m)^\[PROCESS-RUN\] exited pid=({PID}) code=({STATUS})\r?$",
                           "Setup process exit")
    exec_exit = raw_line(setup, SETUP_EXIT)
    clean = raw_line(setup, VFS_CLEAN)
    gui_load = raw_line(gui, GUI_LOAD)
    # Includes the Setup slice and any idle gap. A late GUI load cannot
    # lend authority to earlier fixture, compositor or broker evidence.
    before_gui = serial[:second + gui_load.start()]
    require(not any(tag in before_gui for tag in GUI_EVIDENCE),
            "typed GUI evidence precedes the foreground GUI load")
    require(load.start() < applied.start() < process.start() < exec_exit.start() < clean.start()
            and int(process[2]) == 0 and 0 < int(process[1]) <= 0xFFFF_FFFF,
            "Setup load/apply/PID/exit/VFS records not in successful order")
    for line, absolute in ((SETUP_LOAD, first + load.start()), (SETUP_APPLIED, first + applied.start()),
                           (SETUP_EXIT, first + exec_exit.start()), (GUI_LOAD, second + gui_load.start())):
        require(raw_line(serial, line).start() == absolute, f"raw record outside its command scope: {line}")
    return int(process[1])


def check_children(gui, transfers, setup_pid):
    pids = transfers["rust_pid"], transfers["cpp_pid"]
    require(all(0 < pid <= 0xFFFF_FFFF for pid in pids) and len({*pids, setup_pid}) == 3,
            "typed publisher PID not a distinct native child")
    load = raw_line(gui, GUI_LOAD).start()
    cleared = exact_line(gui, CLEARED)
    require(load < cleared, "clipboard clear precedes the GUI launch")
    preceding = cleared
    for app, pid, clients_left, ex in zip(PORTS, pids, (1, 0), EXITS):
        exiting = exact_record(gui, rf"(?m)^\[PROCESS-RUN\] exited pid={pid} code=({STATUS})\r?$",
                               f"{app} kernel process exit")
        wait = exact_record(gui, rf"(?m)^\[WAIT\] pid={pid} kind=([0-9]+) code=({STATUS})\r?$",
                            f"{app} kernel wait")
        gui_exit = exact_line(gui, ex)
        reap = exact_record(gui, rf"(?m)^\[STDOUT\] gui_server: reaped client pid={pid} "
                            r"clients=([0-9]+) \(spawn slot freed\)\r?$", f"{app} compositor reap")
        require(exiting[1] == "0" and wait[1] == "0" and wait[2] == "0"
                and int(reap[1]) == clients_left and preceding < exiting.start() < wait.start()
                < gui_exit < reap.start(), f"{app} exit/wait/reap mismatched its transfer PID")
        preceding = reap.start()


def exact_line(text, marker):
    hits = list(re.finditer(r"(?m)^(?:\[STDOUT\] )?" + re.escape(marker) + r"\r?$", text))
    require(len(hits) == 1, f"expected one exact fixture line: {marker}")
    return hits[0].start()


def verify_trace(gui):
    markers = {x: exact_line(gui, x) for x in
               (RENAME, URI, CANCEL, ORIGINAL, PUBLISHED, DENIED, ROUND_TRIP, CLEARED, *EXITS)}
    phases = [markers[x] for x in (RENAME, URI, CANCEL, ORIGINAL)]
    require(phases == sorted(phases), "URI/cancel/typed-copy phases out of order")
    require(markers[ORIGINAL] < min(markers[PUBLISHED], markers[DENIED]) and
            max(markers[PUBLISHED], markers[DENIED]) < markers[ROUND_TRIP] < markers[CLEARED] <
            min(markers[x] for x in EXITS), "reverse offer/denial/cleanup phases out of order")
    events = [(m.start(), m[1], int(m[2]), m[3], int(m[4]), int(m[5]) if m[5] else None)
              for m in TRACE.finditer(gui)]
    offers = [e for e in events if e[1] == "rx" and e[3] == "ClipboardOffer"]
    require(len(offers) == 2 and offers[0][2] != offers[1][2], "expected two distinct fixture publishers")
    rust, cpp = (e[2] for e in offers)
    require(offers[0][0] < markers[RENAME] and markers[ORIGINAL] < offers[1][0] < markers[PUBLISHED],
            "clipboard publication ordering differs")
    reads = [e for e in events if e[1] == "rx" and e[3] == "ClipboardRead"]
    require([e[2] for e in reads] == [cpp, cpp, cpp, rust, rust], "unexpected clipboard reader/order")
    lower = [RENAME, URI, CANCEL]
    upper = [URI, CANCEL, ORIGINAL]
    transfer_ids = set()
    for i, status in enumerate((0, 6, 0)):
        start = reads[i][0]
        end = markers[upper[i]]
        require(markers[lower[i]] < start < end, "C++ read outside its explicit input phase")
        finished = [e for e in events if start < e[0] < end and
                    e[1:4] == ("tx", cpp, "Finished")]
        require(len(finished) == 1 and finished[0][5] == status and
                finished[0][4] > 0 and finished[0][4] not in transfer_ids,
                "C++ received wrong Finished status, transfer or duplicate")
        transfer_ids.add(finished[0][4])

    unfocused, focused = (e[0] for e in reads[3:])
    require(offers[1][0] < unfocused < markers[DENIED] < focused < markers[ROUND_TRIP],
            "Rust focus-negative/positive reads not in order")
    # The exact Denied status and absent payload are asserted by the Rust app.
    # Protocol Runtime::reply does not emit a tx trace for this early denial.
    require(not any(unfocused < e[0] < focused and e[1:3] == ("tx", rust)
                    and e[3] in ("Offer", "Data") for e in events),
            "broker offered or delivered payload to the unfocused reader")
    reverse = [e for e in events if focused < e[0] < markers[ROUND_TRIP] and
               e[1:3] == ("tx", rust) and e[3] in ("Offer", "Data", "Finished")]
    require([e[3] for e in reverse] == ["Offer", "Data", "Finished"] and
            len({e[4] for e in reverse}) == 1 and reverse[0][4] > 0 and reverse[2][5] == 0,
            "reverse capability delivery not tied to one successful transfer")
    clears = [e for e in events if e[1:4] == ("rx", rust, "ClipboardClear")]
    require(len(clears) == 1 and markers[ROUND_TRIP] < clears[0][0] < markers[CLEARED],
            "the fixture did not clear the snapshot after reading")
    require(any(clears[0][0] < e[0] < markers[CLEARED] and
                e[1:5] == ("tx", rust, "ClipboardChanged", 0) for e in events),
            "broker did not send the empty clipboard notice")
    require(not any(e[1] == "rx" and e[3] == "FileMove" for e in events),
            "read-only Move unexpectedly entered the broker")
    return {"rust_pid": rust, "cpp_pid": cpp, "cpp_read_statuses": [0, 6, 0],
            "reverse_transfer": reverse[0][4]}


def verify_run(markers_path, result_path, serial_path):
    spec = locked_markers(markers_path)
    result = json.loads(result_path.read_text())
    require(result["ok"] is True and result["booted"] is True and result["markers_checked"] is True and
            result["exit_code"] == 0 and result["missing_markers"] == [] and result["forbidden_hits"] == [],
            "the QEMU wrapper did not finish cleanly with unchanged marker budget")
    serial = serial_path.read_bytes().decode("utf-8")
    require(len(serial) == result["full_serial_len"], "raw serial/result length mismatch")
    for marker in spec["required"]:
        require(marker in serial, f"missing required marker in raw serial: {marker}")
    for rule in spec["forbidden"]:
        at = 0 if isinstance(rule, str) else serial.find(rule["after"])
        require(at >= 0, "missing forbidden-rule phase boundary")
        forbidden = rule if isinstance(rule, str) else rule["marker"]
        require(forbidden not in serial[at:], f"forbidden marker in raw serial: {forbidden}")
    require("[PROCESS-RUN] VFS handles leaked" not in serial, "foreground VFS reported leaked handles")
    commands = result["commands"]
    require(tuple(c["command"] for c in commands) == COMMANDS and all(not c["timed_out"] for c in commands),
            "wrong or incomplete setup/desktop commands")
    setup, gui = (c["serial_output"] for c in commands)
    setup_pid = check_setup(serial, setup, gui)
    for port in PORTS:
        exact_line(gui, "[GUI-PRESENT] app=" + port)
    transfers = verify_trace(gui)
    check_children(gui, transfers, setup_pid)
    return {**transfers, "setup_pid": setup_pid, "setup_vfs_clean": True, "typed_children_reaped": True}



def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("markers", "result", "serial"):
        parser.add_argument("--" + name, required=True, type=Path)
    args = parser.parse_args()
    try:
        print(json.dumps(verify_run(args.markers, args.result, args.serial), indent=2))
    except (OSError, ValueError, KeyError) as error:
        parser.exit(1, f"typed clipboard qualification failure: {error}\n")


if __name__ == "__main__":
    main()
