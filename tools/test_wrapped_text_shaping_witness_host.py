#!/usr/bin/env python3
"""Host-only staging and synthetic serial controls for the optional wrap witness."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import tomllib
import unittest
from unittest.mock import patch

import check_wrapped_text_shaping_guest as oracle

sys.path.insert(0, str(Path(__file__).resolve().parent / "sdk"))
import stage_text_shaping_smoke as stage


class WrappedWitness(unittest.TestCase):
    def setUp(self):
        self.contract = json.loads(oracle.MARKERS.read_text())
        self.proofs = oracle.witnesses(self.contract)
        self.serial = "\r\n".join([
            "[EXEC] /app/boot_selftest returned code=0",
            "[PROCESS-RUN] VFS handles clean",
            f"root@dunit:~# {oracle.READY}",
            oracle.START, *self.proofs,
            "[PROCESS-RUN] exited pid=2 code=0", oracle.EXIT, oracle.CLEAN,
        ]) + "\r\n"

    def test_exact_marker_contract_matches_actual_fixture_source(self):
        source = (oracle.MARKERS.parent / "wrapped-native.rs").read_text()
        for marker in self.contract["required"][1:-1]:
            self.assertEqual(source.count(f'"{marker}"'), 1)
        run = self.contract["run"]
        self.assertEqual(run["config"], "limine_test_terminal.conf")
        self.assertEqual(run["command_actions"], {f"exec {oracle.APP}": [
            {"wait_marker": oracle.EXIT}, {"wait_marker": oracle.CLEAN},
        ]})
        self.assertEqual(self.contract["forbidden"], ["[PANIC]", "[P4-TEXT-WRAP] FAIL", {
            "marker": "[USER-FAULT]", "after": oracle.READY,
        }])

    def test_accepts_one_attributed_run_and_either_exact_readiness_form(self):
        self.assertEqual(oracle.verify(self.serial, self.contract), 4)
        self.assertEqual(oracle.verify(self.serial.replace("root@dunit:~# ", ""), self.contract), 4)

    def test_rejects_missing_repeated_wrong_origin_and_reordered_reports(self):
        row, selection, fallback, limits = self.proofs
        for bad in (
            self.serial.replace(row, ""),
            self.serial.replace(selection, row),
            self.serial.replace(fallback, fallback.replace("[STDOUT]", "[STDERR]")),
            self.serial.replace(row, "") + row,
            row + "\n" + self.serial,
            self.serial.replace(limits, limits + "\n[STDOUT] [P4-TEXT-WRAP] FAIL extra"),
            self.serial.replace(row, "[STDOUT] noise " + row.removeprefix("[STDOUT] ")),
        ):
            with self.subTest(bad=bad), self.assertRaisesRegex(ValueError, "wrapped-shaping witness"):
                oracle.verify(bad, self.contract)
        lines = self.serial.splitlines()
        a, b = lines.index(row), lines.index(selection)
        lines[a], lines[b] = lines[b], lines[a]
        with self.assertRaisesRegex(ValueError, "reordered"):
            oracle.verify("\n".join(lines), self.contract)

    def test_rejects_fault_wrong_exec_status_and_stale_or_leaked_cleanup(self):
        for bad, reason in (
            (self.serial + "[PANIC] test", "panic"),
            (self.serial + "[USER-FAULT] test", "user fault"),
            (self.serial.replace(oracle.START, "[STDOUT] " + oracle.START), "one attributed"),
            (self.serial.replace(oracle.EXIT, oracle.EXIT + "\n[EXEC] loading /app/other"), "one attributed"),
            (self.serial.replace(oracle.EXIT, oracle.EXIT.replace("code=0", "code=3")), "exit zero"),
            (self.serial.replace("exited pid=2 code=0", "exited pid=2 code=3"), "process exit zero"),
            (self.serial.replace("exited pid=2 code=0", "exited pid=0 code=0"), "process exit zero"),
            (self.serial.removesuffix(oracle.CLEAN + "\r\n"), "clean VFS"),
            (self.serial.replace(oracle.EXIT, oracle.CLEAN + "\n" + oracle.EXIT), "clean VFS"),
            (self.serial + "[PROCESS-RUN] VFS handles leaked", "clean VFS"),
            (self.serial.replace(oracle.READY, "[STDOUT] " + oracle.READY), "Terminal readiness"),
            (self.serial + oracle.READY, "Terminal readiness"),
        ):
            with self.subTest(reason=reason), self.assertRaisesRegex(ValueError, reason):
                oracle.verify(bad, self.contract)

    def test_serial_cli_rejects_spoofed_witness(self):
        with tempfile.TemporaryDirectory() as work:
            serial = Path(work) / "qemu-serial.full.log"
            cmd = [sys.executable, str(Path(oracle.__file__)), str(serial)]
            serial.write_text(self.serial)
            result = subprocess.run(cmd, text=True, capture_output=True)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn("4 ordered foreground witnesses", result.stdout)
            serial.write_text(self.serial.replace(self.proofs[0], self.proofs[0] + " suffix"))
            result = subprocess.run(cmd, text=True, capture_output=True)
            self.assertEqual(result.returncode, 1, result.stdout)
            self.assertIn("misattributed", result.stderr)

    def test_stage_defaults_to_exact_line_uses_active_opt_in_and_rejects_missing_fixture(self):
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            sdk, kit = root / "sealed SDK", root / "sealed kit"
            vendored = ((sdk, "sdk-control-1.0.0"), (kit, "kit-control-1.0.0"))
            for package, name in vendored:
                (package / "vendor" / name).mkdir(parents=True)
            (kit / "fixtures").mkdir()
            (kit / "fixtures/native.rs").write_bytes(b"default source\n")
            (kit / "fixtures/wrapped-native.rs").write_bytes(b"separate wrapped source\n")
            default, wrapped, missing = (root / f"project {name}" for name in ("line", "wrap", "missing"))
            # This tests the selection/transaction, not production seal verification.
            with patch.object(stage.bundle, "verify") as sdk_verify, \
                    patch.object(stage.text_shaping_kit, "verify") as kit_verify:
                stage.stage(sdk, kit, default)
                stage.stage(sdk, kit, wrapped, fixture="wrapped")
                self.assertEqual(sdk_verify.call_count, 2)
                self.assertEqual(kit_verify.call_count, 2)
                for entry, name, source in (
                    (default, "p4_text_shaping_kit_smoke", "native.rs"),
                    (wrapped, "p4_text_shaping_wrap_smoke", "wrapped-native.rs"),
                ):
                    manifest = tomllib.loads((entry / "Cargo.toml").read_text())
                    self.assertEqual(manifest["package"]["name"], name)
                    self.assertEqual((entry / "src/main.rs").read_bytes(), (kit / "fixtures" / source).read_bytes())
                    self.assertEqual((entry / ".cargo/config.toml").read_text(), stage.text_shaping_kit.CONFIG)
                    for owner, dependency in vendored:
                        linked = entry / "vendor" / dependency
                        self.assertTrue(linked.is_symlink())
                        self.assertEqual(linked.resolve(), owner / "vendor" / dependency)
                (kit / "fixtures/wrapped-native.rs").unlink()
                with self.assertRaises(FileNotFoundError):
                    stage.stage(sdk, kit, missing, fixture="wrapped")
                self.assertFalse(missing.exists())


if __name__ == "__main__":
    unittest.main()
