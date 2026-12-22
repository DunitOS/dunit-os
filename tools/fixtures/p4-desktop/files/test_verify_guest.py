#!/usr/bin/env python3
"""Host-only scope and transfer negatives for the exact typed guest witness."""

import copy
import hashlib
import json
from pathlib import Path
import unittest

import verify_guest as v

MARKERS = Path(__file__).with_name("markers.json")
SETUP = [
    v.SETUP_LOAD, "[ELF-TEST] userspace app started", v.SETUP_APPLIED,
    "[PROCESS-RUN] exited pid=2 code=0", v.SETUP_EXIT, v.VFS_CLEAN, "root@dunit:~# ",
]


def rx(pid, kind):
    return f"[STDOUT] [XFR] rx pid={pid} kind={kind} transfer=0 captured=false"


def tx(pid, kind, transfer, status=0):
    return f"[STDOUT] [XFR] tx pid={pid} kind={kind} transfer={transfer} arg0={status}"


def gui(denial_first):
    ordering = [v.DENIED, v.PUBLISHED] if denial_first else [v.PUBLISHED, v.DENIED]
    return [
        v.GUI_LOAD, "[PROCESS-RUN] exited pid=4 code=0", "[WAIT] pid=4 kind=0 code=0",
        *(ex.replace("[GUI-EXIT]", "[GUI-PRESENT]").removesuffix(" kind=0 code=0") for ex in v.EXITS),
        "[STDOUT] [P4TYPED] Rust ready", "[STDOUT] [P4TYPED] C++ ready",
        rx(41, "ClipboardOffer"), v.RENAME,
        rx(42, "ClipboardRead"), tx(42, "Finished", 11), v.URI,
        rx(42, "ClipboardRead"), tx(42, "Finished", 12, 6), v.CANCEL,
        rx(42, "ClipboardRead"), tx(42, "Finished", 13), v.ORIGINAL,
        rx(42, "ClipboardOffer"), rx(41, "ClipboardRead"),
        *ordering, rx(41, "ClipboardRead"),
        tx(41, "Offer", 20), tx(41, "Data", 20), tx(41, "Finished", 20),
        v.ROUND_TRIP, rx(41, "ClipboardClear"), tx(41, "ClipboardChanged", 0), v.CLEARED,
        "[PROCESS-RUN] exited pid=41 code=0", "[WAIT] pid=41 kind=0 code=0",
        "[STDOUT] " + v.EXITS[0], "[STDOUT] ",
        "[STDOUT] gui_server: reaped client pid=41 clients=1 (spawn slot freed)",
        "[PROCESS-RUN] exited pid=42 code=0", "[WAIT] pid=42 kind=0 code=0",
        "[STDOUT] " + v.EXITS[1], "[STDOUT] ",
        "[STDOUT] gui_server: reaped client pid=42 clients=0 (spawn slot freed)",
    ]


def blob(lines):
    return "\r\n".join([*lines, ""])


class Raw:
    def __init__(self, value):
        self.value = value

    def read_bytes(self):
        return self.value.encode()

    def read_text(self):
        return self.value


class TypedGuest(unittest.TestCase):
    def evidence(self, setup=None, desktop=None, denial_first=True, suffix=""):
        one = blob(SETUP if setup is None else setup)
        two = blob(gui(denial_first) if desktop is None else desktop)
        serial = blob(["root@dunit:~# [TERM-007] Starting main loop"]) + one + two + suffix
        commands = [{"command": name, "serial_output": scope, "timed_out": False}
                    for name, scope in zip(v.COMMANDS, (one, two))]
        result = {"ok": True, "booted": True, "exit_code": 0, "markers_checked": True,
                  "missing_markers": [], "forbidden_hits": [], "full_serial_len": len(serial),
                  "commands": commands}
        return serial, result

    def verify(self, serial, result):
        return v.verify_run(MARKERS, Raw(json.dumps(result)), Raw(serial))

    def test_exact_manifest_adds_only_three_setup_waits(self):
        data = MARKERS.read_bytes()
        parsed = v.locked_markers(MARKERS)
        actions = parsed["run"]["command_actions"]
        self.assertEqual(list(actions), list(v.COMMANDS))
        self.assertEqual(actions[v.COMMANDS[0]], [
            {"wait_marker": "[STDOUT] setup: full desktop applied", "timeout": 30},
            {"wait_marker": "[EXEC] /app/setup returned code=0", "timeout": 30},
            {"wait_marker": "[PROCESS-RUN] VFS handles clean", "timeout": 30},
        ])
        self.assertEqual(len(actions[v.COMMANDS[1]]), 62)
        self.assertEqual(sum(map(len, actions.values())), 65)
        extra = (b'      "exec /app/setup import-desktop /assets/p4-typed-files/startup.toml": [\n'
                 b'        {"wait_marker": "[STDOUT] setup: full desktop applied", "timeout": 30},\n'
                 b'        {"wait_marker": "[EXEC] /app/setup returned code=0", "timeout": 30},\n'
                 b'        {"wait_marker": "[PROCESS-RUN] VFS handles clean", "timeout": 30}\n'
                 b'      ],\n')
        self.assertEqual(data.count(extra), 1)
        old = data.replace(extra, b"")
        self.assertEqual(hashlib.sha256(old).hexdigest(),
                         "ef9d77a484cd92bb44dde5b6496dc2e7f7126454c2ecbed9eabf6f1bee14b957")
        with self.assertRaisesRegex(ValueError, "action bytes"):
            v.locked_markers(Raw(old.decode()))

    def test_successful_scopes_wait_reaps_and_scheduling(self):
        for ordering in (True, False):
            with self.subTest(ordering=ordering):
                got = self.verify(*self.evidence(denial_first=ordering))
                self.assertEqual((got["setup_pid"], got["rust_pid"], got["cpp_pid"]), (2, 41, 42))
                self.assertEqual((got["cpp_read_statuses"], got["reverse_transfer"]), ([0, 6, 0], 20))
                self.assertTrue(got["setup_vfs_clean"])
                self.assertTrue(got["typed_children_reaped"])

    def test_original_coalesced_shape_and_overlapping_slices_fail(self):
        serial, result = self.evidence()
        setup, desktop = result["commands"]
        merged = setup["serial_output"] + desktop["serial_output"]
        for orig in ("", setup["serial_output"]):
            badly = copy.deepcopy(result)
            badly["commands"][0]["serial_output"] = orig
            badly["commands"][1]["serial_output"] = merged
            with self.assertRaisesRegex(ValueError, "scope"):
                self.verify(serial, badly)

    def test_gui_evidence_cannot_precede_its_foreground_load(self):
        later = gui(True)
        later.remove(v.GUI_LOAD)
        later.insert(later.index(v.CLEARED), v.GUI_LOAD)
        with self.assertRaisesRegex(ValueError, "evidence precedes"):
            self.verify(*self.evidence(desktop=later))
        for marker in ("[STDOUT] [P4TYPED] Rust ready", "[STDOUT] [XFR] clipboard transfer=0",
                       "[GUI-PRESENT] app=p4_rust_typed_files", "[STDOUT] gui_server: start"):
            desktop = gui(True)
            if marker in desktop:
                desktop.remove(marker)
            desktop.insert(0, marker)
            with self.subTest(marker=marker), self.assertRaisesRegex(ValueError, "evidence precedes"):
                self.verify(*self.evidence(desktop=desktop))
        with self.assertRaisesRegex(ValueError, "evidence precedes"):
            self.verify(*self.evidence(setup=[*SETUP, "[STDOUT] [XFR] clipboard transfer=0"]))

    def test_setup_missing_prefixed_duplicate_or_wrong_order(self):
        for raw, why in [
            ([x for x in SETUP if x != v.VFS_CLEAN], "VFS handles clean"),
            (['[STDOUT] ' + x if x == v.SETUP_EXIT else x for x in SETUP], "returned code=0"),
            (['[STDOUT] ' + x if "exited pid=2" in x else x for x in SETUP], "Setup process exit"),
            (SETUP[:4] + [v.SETUP_APPLIED] + SETUP[4:], "desktop applied"),
            (SETUP[:4] + [SETUP[5], SETUP[4]] + SETUP[6:], "not in successful order"),
            ([x.replace("pid=2", "pid=42") for x in SETUP], "distinct native child"),
            ([x.replace("pid=2 code=0", "pid=2 code=1") for x in SETUP], "not in successful order"),
        ]:
            with self.subTest(why=why), self.assertRaisesRegex(ValueError, why):
                self.verify(*self.evidence(setup=raw))

    def test_gui_child_must_wait_and_reap_the_authenticated_pid(self):
        raw = gui(True)
        for original, wrong, why in [
            ("[WAIT] pid=41 kind=0 code=0", "[WAIT] pid=43 kind=0 code=0", "kernel wait"),
            ("[WAIT] pid=41 kind=0 code=0", "[STDOUT] [WAIT] pid=41 kind=0 code=0", "kernel wait"),
            ("[PROCESS-RUN] exited pid=42 code=0", "[PROCESS-RUN] exited pid=42 code=-1", "mismatched"),
            ("[STDOUT] gui_server: reaped client pid=42 clients=0 (spawn slot freed)",
             "[STDOUT] gui_server: reaped client pid=43 clients=0 (spawn slot freed)", "compositor reap"),
        ]:
            with self.subTest(wrong=wrong), self.assertRaisesRegex(ValueError, why):
                self.verify(*self.evidence(desktop=[wrong if x == original else x for x in raw]))
        with self.assertRaisesRegex(ValueError, "kernel wait"):
            self.verify(*self.evidence(desktop=raw + ["[WAIT] pid=41 kind=0 code=0"]))

    def test_original_transfer_negatives_and_forbidden_lines_preserved(self):
        raw = blob(gui(True))
        for bad in (
            raw.replace("transfer=12 arg0=6", "transfer=12 arg0=0"),
            raw.replace("transfer=12 arg0=6", "transfer=11 arg0=6"),
            raw.replace(v.DENIED, tx(41, "Data", 66) + "\r\n" + v.DENIED),
            raw.replace(v.DENIED, tx(41, "Offer", 66) + "\r\n" + v.DENIED),
            raw.replace(v.DENIED, v.DENIED + " (not exact)"),
            raw.replace("kind=Data transfer=20", "kind=Data transfer=21"),
            raw.replace("kind=ClipboardChanged transfer=0", "kind=ClipboardChanged transfer=21"),
            raw.replace(rx(41, "ClipboardClear"), rx(41, "FileMove") + "\r\n" + rx(41, "ClipboardClear")),
            raw.replace(v.EXITS[1], v.EXITS[1].replace("code=0", "code=2")),
        ):
            with self.assertRaises(ValueError):
                v.verify_trace(bad)
        for forbidden in ("[PROCESS-RUN] VFS handles leaked", "[USER-FAULT] pid=5", "[P4TYPED] FAIL"):
            with self.assertRaises(ValueError):
                self.verify(*self.evidence(suffix=blob([forbidden])))
        serial, result = self.evidence()
        with self.assertRaisesRegex(ValueError, "wrapper"):
            self.verify(serial, result | {"exit_code": 1})


if __name__ == "__main__":
    unittest.main()
