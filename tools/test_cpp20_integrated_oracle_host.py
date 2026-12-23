#!/usr/bin/env python3
"""Synthetic controls for the raw witness contract; never runs a guest."""

import json
from pathlib import Path
import tempfile
import unittest

from verify_cpp20_integrated_guest import CLEAN, MODES, READY, verify

MANIFEST = Path(__file__).with_name("cpp20_integrated_markers.json")


def scene(mode, parent, child):
    trace, success = MODES[mode]
    path = f"/app/cpp20_integrated_{mode}"
    return "\n".join((
        f"[EXEC] loading {path}",
        f"[PROCESS-RUN] exited pid={child} code=0",
        f"[WAIT] pid={child} kind=0 code=0",
        f"[STDOUT] [SDK-INTEGRATED] {mode} parent={parent} child={child} trace={trace}",
        f"[STDOUT] [SDK-INTEGRATED] {success}",
        f"[PROCESS-RUN] exited pid={parent} code=0",
        f"[EXEC] {path} returned code=0",
        CLEAN,
        "",
    ))


class ScopeTests(unittest.TestCase):
    def replay(self, static=None, pie=None, *, extra="", scopes=None, update=None,
               boot=f"root@dunit:~# {READY}"):
        static = scene("static", 2, 3) if static is None else static
        pie = scene("pie", 6, 7) if pie is None else pie
        raw = f"{boot}\n{static}{pie}{extra}"
        scopes = (static, pie) if scopes is None else scopes
        data = {"ok": True, "booted": True, "markers_checked": True, "exit_code": 0,
                "missing_markers": [], "forbidden_hits": [], "full_serial_len": len(raw),
                "commands": [{"command": f"exec /app/cpp20_integrated_{mode}",
                              "serial_output": scope, "timed_out": False}
                             for mode, scope in zip(MODES, scopes, strict=True)]}
        data.update(update or {})
        with tempfile.TemporaryDirectory() as work:
            serial = Path(work) / "serial"
            result = Path(work) / "result.json"
            serial.write_text(raw)
            result.write_text(json.dumps(data))
            return verify(MANIFEST, result, serial)

    def test_exact_two_scopes(self):
        self.assertEqual(self.replay(), {"static": {"parent": 2, "child": 3, "trace": "CUAVRBTJSD"},
                                         "pie": {"parent": 6, "child": 7, "trace": "CUAVRBTJXD"}})

    def test_terminal_ready_must_be_an_exact_native_record(self):
        self.assertEqual(self.replay(boot=READY), self.replay())
        for boot in (f"boot prompt {READY}", f"[STDOUT] {READY}",
                     f"root@dunit:~# {READY} unexpected",
                     f"{READY}\nroot@dunit:~# {READY}",
                     f"{READY}\n[STDOUT] {READY}"):
            with self.subTest(boot=boot), self.assertRaises(ValueError):
                self.replay(boot=boot)

    def test_exit_zero_must_be_a_json_integer(self):
        for value in (False, True, 0.0, "0", None, 1):
            with self.subTest(value=value), self.assertRaises(ValueError):
                self.replay(update={"exit_code": value})

    def test_empty_or_coalesced_scopes(self):
        static, pie = scene("static", 2, 3), scene("pie", 6, 7)
        for scopes in (("", static + pie), (static + pie, pie), (pie, static)):
            with self.subTest(scopes=scopes), self.assertRaises(ValueError):
                self.replay(static, pie, scopes=scopes)

    def test_late_foreground_load(self):
        pie = scene("pie", 6, 7)
        load, _, rest = pie.partition("\n")
        with self.assertRaises(ValueError):
            self.replay(pie=rest + load + "\n")

    def test_wrong_or_missing_child_and_tls(self):
        pie = scene("pie", 6, 7)
        for old, new in (("pid=7 kind=0", "pid=8 kind=0"), ("kind=0 code=0", "kind=1 code=-14"),
                         ("CUAVRBTJXD", "CUAVRBJXD"), ("CUAVRBTJXD", "CUAVRBJT XD")):
            with self.subTest(old=old, new=new), self.assertRaises(ValueError):
                self.replay(pie=pie.replace(old, new))

    def test_raw_fault_and_hidden_contradictory_status(self):
        for extra in ("[USER-FAULT] invalid access\n", "[PROCESS-RUN] exited pid=7 code=4\n",
                      "[WAIT] pid=7 kind=1 code=-14\n", "[STDOUT] [SDK-INTEGRATED] unexpected\n"):
            with self.subTest(extra=extra), self.assertRaises(ValueError):
                self.replay(extra=extra)

    def test_non_successful_harness_and_bad_pids(self):
        for update in ({"ok": False}, {"forbidden_hits": ["test"]}, {"markers_checked": False},
                       {"full_serial_len": 1}):
            with self.subTest(update=update), self.assertRaises(ValueError):
                self.replay(update=update)
        for parent, child in ((6, 6), (0, 7), (6, 4294967296), (3, 7)):
            with self.subTest(parent=parent, child=child), self.assertRaises(ValueError):
                self.replay(pie=scene("pie", parent, child))


if __name__ == "__main__":
    unittest.main()
