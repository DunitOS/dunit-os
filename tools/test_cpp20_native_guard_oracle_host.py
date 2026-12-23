#!/usr/bin/env python3
"""Synthetic raw-oracle controls only; these do not run the native fixture."""

import copy
import json
from pathlib import Path
import tempfile
import unittest

import verify_cpp20_native_guard_guest as guard

MANIFEST = Path(__file__).with_name("cpp20_native_guard_markers.json")


def scope(mode, start):
    owner, contender, child = range(start + 1, start + 4)
    app = f"/app/cpp20_guard_{mode}"
    return "\r\n".join((
        f"[EXEC] loading {app}",
        f"[THREAD] ready tid={owner} pid={start}",
        f"[THREAD] ready tid={contender} pid={start}",
        f"[THREAD] exited tid={contender} pid={start} code=0",
        f"[THREAD] exited tid={owner} pid={start} code=0",
        f"[THREAD] joined tid={owner} kind=0 code=0",
        f"[THREAD] joined tid={contender} kind=0 code=0",
        f"[STDOUT] [CPP-GUARD] positive mode={mode} parent={start} main_tid={start} "
        f"owner={owner} contender={contender} init=1 readers=2 payload=5971e3ac",
        f"[STDOUT] [CPP-GUARD] armed mode={mode} parent={start} child={child} tid={child}",
        "[STDERR] libc++abi: ",
        guard.ABORT,
        f"[WAIT] pid={child} kind=6 code=-6",
        f"[STDOUT] [CPP-GUARD] passed mode={mode} parent={start} child={child} posix_sig=6",
        f"[PROCESS-RUN] exited pid={start} code=0",
        f"[EXEC] {app} returned code=0",
        guard.CLEAN,
        "",
    ))


def specimen(static=None, pie=None, tail=""):
    samples = [scope("static", 2) if static is None else static, scope("pie", 8) if pie is None else pie]
    raw = f"root@dunit:~# {guard.READY}\r\n" + "".join(samples) + tail
    return raw, {"ok": True, "booted": True, "markers_checked": True, "exit_code": 0,
                 "missing_markers": [], "forbidden_hits": [], "full_serial_len": len(raw),
                 "commands": [{"command": f"exec /app/cpp20_guard_{mode}", "serial_output": sample,
                               "timed_out": False} for mode, sample in zip(guard.MODES, samples, strict=True)]}


class GuardOracle(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)

    def verify(self, raw, result, manifest=MANIFEST):
        serial, outcome = self.root / "serial", self.root / "result"
        serial.write_bytes(raw.encode("utf-8"))
        outcome.write_text(json.dumps(result), encoding="utf-8")
        return guard.verify(manifest, outcome, serial)

    def test_paired_scope_binds_exact_workers_armed_child_and_abort(self):
        summary = self.verify(*specimen())
        self.assertEqual(summary["modes"]["static"]["workers"], [3, 4])
        self.assertEqual(summary["modes"]["pie"]["workers"], [9, 10])
        self.assertEqual(summary["modes"]["pie"]["recursion_pid"], 11)
        self.assertEqual(summary["modes"]["pie"]["native_wait"], [6, -6])
        self.assertEqual(summary["modes"]["static"]["posix_wait_signal"], 6)

    def test_wrong_payload_or_worker_status_rejected(self):
        for before, after in (
            ("owner=3 contender=4", "owner=3 contender=3"),
            ("payload=5971e3ac", "payload=5971e3ad"),
            ("init=1 readers=2", "init=2 readers=2"),
            ("ready tid=4 pid=2", "ready tid=4 pid=6"),
            ("exited tid=4 pid=2 code=0", "exited tid=4 pid=2 code=-3"),
            ("joined tid=4 kind=0 code=0", "joined tid=4 kind=1 code=0"),
            (guard.ABORT, "[STDERR] arbitrary child crash"),
            (guard.CLEAN, "[PROCESS-RUN] VFS handles leaked"),
        ):
            with self.subTest(after=after), self.assertRaises(ValueError):
                self.verify(*specimen(static=scope("static", 2).replace(before, after)))

    def test_only_exact_same_child_sigabrt_is_accepted(self):
        value = scope("static", 2)
        wait = "[WAIT] pid=5 kind=6 code=-6"
        for label, changed in (
            ("other child", value.replace(wait, "[WAIT] pid=6 kind=6 code=-6")),
            ("group cancellation", value.replace(wait, "[WAIT] pid=5 kind=0 code=-6")),
            ("wrong signal", value.replace(wait, "[WAIT] pid=5 kind=6 code=-9")),
            ("wrong POSIX signal", value.replace("posix_sig=6", "posix_sig=9")),
            ("legacy exit byte", value.replace("posix_sig=6", "posix_exit=250")),
            ("legacy kind and exit together", value.replace(wait, "[WAIT] pid=5 kind=0 code=-6")
                                                 .replace("posix_sig=6", "posix_exit=250")),
        ):
            with self.subTest(label=label), self.assertRaises(ValueError):
                self.verify(*specimen(static=changed))

    def test_exact_recursion_requires_armed_then_diagnostic_then_wait(self):
        armed = "[STDOUT] [CPP-GUARD] armed mode=static parent=2 child=5 tid=5\r\n"
        for changed in (
            scope("static", 2).replace(armed, "", 1),
            scope("static", 2).replace(armed, "", 1).replace(guard.ABORT, guard.ABORT + "\r\n" + armed, 1),
        ):
            with self.subTest(changed=changed), self.assertRaises(ValueError):
                self.verify(*specimen(static=changed))

    def test_out_of_scope_contradictions_and_raw_tail_rejected(self):
        for extra in (
            "[WAIT] pid=5 kind=6 code=-6",  # Out-of-scope duplicate.
            "[WAIT] pid=5 kind=0 code=-6",  # Out-of-scope conflicting status.
            "[PROCESS-RUN] exited pid=2 code=-1",
            "[THREAD] joined tid=3 kind=0 code=1",
            "[PANIC] after reported pass", "[USER-FAULT] after reported pass",
            "[SYSCALL] invalid syscall number: 1145307301",
            guard.ABORT, guard.READY,
        ):
            with self.subTest(extra=extra), self.assertRaises(ValueError):
                self.verify(*specimen(tail=extra + "\r\n"))

    def test_harness_and_exact_pinned_manifest_required(self):
        raw, result = specimen()
        for field in ("booted", "ok", "markers_checked", "full_serial_len"):
            with self.subTest(field=field), self.assertRaises(ValueError):
                self.verify(raw, {**result, field: False})
        for altered in ("timeout", "scope", "order"):
            damaged = copy.deepcopy(result)
            if altered == "timeout":
                damaged["commands"][0]["timed_out"] = True
            elif altered == "scope":
                damaged["commands"][0]["serial_output"] += "not present"
            else:
                damaged["commands"].reverse()
            with self.subTest(altered=altered), self.assertRaises(ValueError):
                self.verify(raw, damaged)
        counterfeit = self.root / "manifest"
        counterfeit.write_bytes(MANIFEST.read_bytes() + b"\n")
        with self.assertRaises(ValueError):
            self.verify(raw, result, counterfeit)


if __name__ == "__main__":
    unittest.main()
