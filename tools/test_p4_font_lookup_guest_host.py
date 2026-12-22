#!/usr/bin/env python3
"""Synthetic log controls and exact stock asset staging, without guest execution."""

import copy
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import tomllib
import unittest

import check_p4_font_lookup_guest as oracle


class FontLookupGuestEvidence(unittest.TestCase):
    def setUp(self):
        self.markers = oracle.load_markers(oracle.FIXTURE / "markers.json")
        self.stdout = ["[STDOUT] " + text for text in self.markers["required"][1:]]
        present_src, present_probe, src_ready, probe_ready, durable, denied, no_read, found, cleared, probe_exit, src_exit = self.stdout
        self.setup = ["root@dunit:~# exec /app/setup import-desktop /assets/p4-font-lookup/startup.toml",
                      "[EXEC] loading /app/setup", "[STDOUT] setup: full desktop applied",
                      "[EXEC] /app/setup returned code=0", "[PROCESS-RUN] VFS handles clean"]
        self.gui = ["root@dunit:~# exec /app/gui_server", "[EXEC] loading /app/gui_server",
                    present_src, src_ready, present_probe, probe_ready,
                    self.rx(5, "ClipboardOffer", 0), self.tx(5, "RequestData", 7),
                    self.rx(5, "Grant", 7), self.rx(5, "ProvideData", 7),
                    self.tx(5, "Result", 7), self.tx(6, "ClipboardChanged", 7),
                    self.rx(6, "ClipboardRead", 0), denied, durable, self.rx(6, "ClipboardRead", 0),
                    self.tx(6, "Offer", 8), self.tx(6, "Data", 8), self.rx(6, "GrantReceived", 8),
                    no_read, found, self.rx(6, "Complete", 8), self.tx(6, "Finished", 8),
                    self.rx(6, "ClipboardClear", 0), self.tx(6, "ClipboardChanged", 0), cleared,
                    probe_exit, self.reap(6, 1), src_exit, self.reap(5, 0)]

    @staticmethod
    def rx(pid, kind, transfer):
        return f"[STDOUT] [XFR] rx pid={pid} kind={kind} transfer={transfer} captured=false"

    @staticmethod
    def tx(pid, kind, transfer, arg0=0):
        return f"[STDOUT] [XFR] tx pid={pid} kind={kind} transfer={transfer} arg0={arg0}"

    @staticmethod
    def reap(pid, clients):
        return f"[STDOUT] gui_server: reaped client pid={pid} clients={clients} (spawn slot freed)"

    def evidence(self, setup=None, gui=None, tail=""):
        setup = "\n".join(self.setup if setup is None else setup) + "\n"
        gui = "\n".join(self.gui if gui is None else gui) + "\n"
        serial = f"[BOOT] firmware=BIOS\nroot@dunit:~# {oracle.READY}\n{setup}{gui}{tail}"
        result = {"ok": True, "booted": True, "markers_checked": True, "full_serial_len": len(serial),
                  "exit_code": 0, "missing_markers": [], "forbidden_hits": [], "commands": [
                      {"command": oracle.SETUP, "timed_out": False, "serial_output": setup},
                      {"command": oracle.GUI, "timed_out": False, "serial_output": gui},
                  ]}
        return serial, result

    def verify(self, **kwargs):
        return oracle.verify(*self.evidence(**kwargs), self.markers)

    def replace(self, before, after):
        changed = list(self.gui)
        changed[changed.index(before)] = after
        return changed

    def test_exact_flow_and_independent_source_ack_order(self):
        expected = {"source_pid": 5, "probe_pid": 6, "publication": 7, "read_transfer": 8}
        self.assertEqual(self.verify(), expected)
        # The source and receiver run independently after publication.
        changed = list(self.gui)
        denied, durable = [changed.index(text) for text in (self.stdout[5], self.stdout[4])]
        changed[denied], changed[durable] = changed[durable], changed[denied]
        self.assertEqual(self.verify(gui=changed), expected)

    def test_rejects_grant_on_negative_read_wrong_id_and_incomplete_delivery(self):
        for changed, error in (
            (self.replace(self.stdout[5], self.tx(6, "Offer", 99) + "\n" + self.stdout[5]), "unfocused"),
            (self.replace(self.rx(5, "Grant", 7), self.rx(6, "Grant", 7)), "bind source"),
            (self.replace(self.rx(5, "ProvideData", 7), self.rx(5, "ProvideData", 19)), "bind source"),
            (self.replace(self.tx(6, "Offer", 8), self.tx(6, "Offer", 7)), "correlated grant"),
            (self.replace(self.rx(6, "GrantReceived", 8), self.rx(6, "GrantReceived", 9)), "correlated grant"),
            (self.replace(self.rx(6, "GrantReceived", 8), ""), "grant acknowledgement"),
            (self.replace(self.tx(6, "Finished", 8), self.tx(6, "Finished", 8, 6)), "completion"),
            (self.replace(self.rx(6, "Complete", 8), self.rx(6, "FileMove", 8)), "completed"),
            (self.replace(self.tx(6, "Data", 8), "[STDOUT] echo " + self.tx(6, "Data", 8)), "misattributed broker"),
        ):
            with self.subTest(error=error), self.assertRaisesRegex(ValueError, error):
                self.verify(gui=changed)

    def test_rejects_result_reordering_cleanup_and_wrong_reap(self):
        for changed, error in (
            (self.replace(self.stdout[6], self.stdout[7]), "exact line"),
            (self.replace(self.tx(6, "ClipboardChanged", 0), self.tx(5, "ClipboardChanged", 0)), "clear notice"),
            (self.replace(self.rx(6, "ClipboardClear", 0), self.rx(5, "ClipboardClear", 0)), "out of order"),
            (self.replace(self.reap(6, 1), self.reap(5, 1)), "clients reaped"),
            (self.replace(self.reap(5, 0), self.reap(5, 1)), "clients reaped"),
            (self.replace(self.stdout[-1], self.stdout[-1].replace("code=0", "code=4")), "exact line"),
            (self.replace(self.stdout[5], "[STDOUT] echo " + self.stdout[5]), "exact line"),
        ):
            with self.subTest(error=error), self.assertRaisesRegex(ValueError, error):
                self.verify(gui=changed)
        with self.assertRaisesRegex(ValueError, "misattributed"):
            self.verify(tail=self.stdout[7])

    def test_rejects_missing_setup_and_untrusted_result_status(self):
        with self.assertRaisesRegex(ValueError, "setup: full desktop applied"):
            self.verify(setup=self.setup[:2] + self.setup[3:])
        for late in ("[PANIC] fake", "[USER-FAULT] fake", "[PROCESS-RUN] VFS handles leaked"):
            with self.subTest(late=late), self.assertRaisesRegex(ValueError, "forbidden|VFS"):
                self.verify(tail=late)
        serial, result = self.evidence()
        for update, error in (({"exit_code": 1}, "marker budget"), ({"full_serial_len": 1}, "length"),
                              ({"markers_checked": False}, "marker budget")):
            with self.subTest(error=error), self.assertRaisesRegex(ValueError, error):
                oracle.verify(serial, result | update, self.markers)
        shifted = copy.deepcopy(result)
        shifted["commands"][1]["serial_output"] += "not on serial"
        with self.assertRaisesRegex(ValueError, "scope differs"):
            oracle.verify(serial, shifted, self.markers)

    def test_requires_setup_results_in_its_own_scope(self):
        actions = self.markers["run"]["command_actions"]
        self.assertEqual(list(actions), [oracle.SETUP, oracle.GUI])
        self.assertEqual(actions[oracle.SETUP], [
            {"wait_marker": "[STDOUT] setup: full desktop applied", "timeout": 30},
            {"wait_marker": "[EXEC] /app/setup returned code=0", "timeout": 30},
            {"wait_marker": "[PROCESS-RUN] VFS handles clean", "timeout": 30},
        ])
        # Complete markers in one coalesced raw slice do not authenticate a
        # separate setup result. This was the first guest attempt's shape.
        serial, result = self.evidence()
        setup, gui = result["commands"]
        gui["serial_output"] = setup["serial_output"] + gui["serial_output"]
        setup["serial_output"] = ""
        with self.assertRaisesRegex(ValueError, "command scope differs from raw serial"):
            oracle.verify(serial, result, self.markers)
        partial = self.setup[:-1]
        with self.assertRaisesRegex(ValueError, "VFS handles clean"):
            self.verify(setup=partial)

    def test_cli_and_exact_manifest(self):
        conf = tomllib.loads((oracle.FIXTURE / "startup.toml").read_text())
        self.assertEqual(list(conf["application"]), [oracle.SOURCE, oracle.PROBE])
        self.assertEqual(conf["startup"], {"entries": [oracle.SOURCE, oracle.PROBE], "self_test": False})
        self.assertEqual(conf["session"], {"restore": False})
        self.assertEqual(conf["transfers"], {"trace": True})
        for app in (oracle.SOURCE, oracle.PROBE):
            self.assertEqual(set(conf["application"][app]), {"name", "exec"})
            self.assertEqual(conf["application"][app]["exec"], f"/app/{app}")
        with tempfile.TemporaryDirectory() as work:
            d = Path(work)
            serial, result = self.evidence()
            (d / "serial").write_text(serial)
            (d / "result").write_text(json.dumps(result))
            this = [sys.executable, oracle.__file__, "--serial", str(d / "serial"), "--result", str(d / "result")]
            observed = subprocess.run(this, capture_output=True, text=True)
            self.assertEqual(observed.returncode, 0, observed.stderr)
            self.assertEqual(json.loads(observed.stdout)["read_transfer"], 8)
            (d / "bad-markers").write_bytes((oracle.FIXTURE / "markers.json").read_bytes() + b"\n")
            observed = subprocess.run(this + ["--markers", str(d / "bad-markers")], capture_output=True, text=True)
            self.assertEqual(observed.returncode, 1)
            self.assertIn("marker bytes differ", observed.stderr)

    def test_assets_reject_wrong_font_and_stage_only_the_synthetic_namespace(self):
        root = Path(__file__).resolve().parents[1]
        with tempfile.TemporaryDirectory() as work:
            d = Path(work)
            stage = [sys.executable, str(oracle.FIXTURE / "stage_assets.py")]
            good = subprocess.run(stage + ["--font-assets", str(root / "assets/fonts"),
                                           "--overlay", str(d / "good")], capture_output=True, text=True)
            self.assertEqual(good.returncode, 0, good.stderr)
            staged = d / "good/assets/p4-font-lookup"
            self.assertEqual(sorted(p.relative_to(staged).as_posix() for p in (d / "good").rglob("*") if p.is_file()), [
                "candidates/00-Sans.ttf", "candidates/10-Mono.ttf", "candidates/20-Mono-alias.TTF",
                "candidates/99-broken.ttf", "candidates/nested.ttf/ignored.ttf", "candidates/readme.txt", "startup.toml",
            ])
            self.assertEqual((staged / "startup.toml").read_bytes(), (oracle.FIXTURE / "startup.toml").read_bytes())
            self.assertEqual((staged / "candidates/20-Mono-alias.TTF").read_bytes(),
                             (root / "assets/fonts/DejaVuSansMono.ttf").read_bytes())
            spoiled = d / "spoiled"
            spoiled.mkdir()
            (spoiled / "DejaVuSansMono.ttf").write_bytes(b"not the pinned font")
            bad = subprocess.run(stage + ["--font-assets", str(spoiled), "--overlay", str(d / "bad")],
                                 capture_output=True, text=True)
            self.assertEqual(bad.returncode, 2)
            self.assertIn("unexpected stock fixture font", bad.stderr)
            self.assertFalse((d / "bad").exists())


if __name__ == "__main__":
    unittest.main()
