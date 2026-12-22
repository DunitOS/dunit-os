#!/usr/bin/env python3
"""The foreground glyph fixture must not register itself in DWM's catalog."""
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from test_sdk_glyph_pressure_cli import EXECUTABLE, EXIT, LOAD, WITNESS, contract, stage_foreground_executable, verify_foreground


class ForegroundGlyphFixture(unittest.TestCase):
    def test_explicit_foreground_only_marker_contract(self):
        suite = contract()
        command = f"exec {EXECUTABLE}"
        self.assertEqual(suite["run"]["cmd"], [command])
        self.assertEqual([x["wait_marker"] for x in suite["run"]["command_actions"][command]], [WITNESS, EXIT])
        self.assertIn(WITNESS, suite["required"])
        self.assertIn(EXIT, suite["required"])

    def test_staged_overlay_has_no_catalog_manifest(self):
        with TemporaryDirectory() as folder, patch("test_sdk_glyph_pressure_cli.check", return_value={"loads": 4}):
            root = Path(folder)
            out = root / "overlay"
            result = stage_foreground_executable(b"synthetic executable", out)
            self.assertEqual(result["path"], EXECUTABLE)
            self.assertEqual([file.relative_to(out).as_posix() for file in out.rglob("*") if file.is_file()],
                             [EXECUTABLE.lstrip("/")])

    def test_actual_scope_ignores_later_unrelated_desktop_failure(self):
        serial = "\n".join((LOAD, "[STDOUT] " + WITNESS, EXIT, "[EXEC] loading /app/setup",
                            "[STDOUT] setup: error: could not load full desktop configuration",
                            "[EXEC] /app/setup returned code=1"))
        self.assertEqual(verify_foreground(serial), {"masks": 640, "lru_and_budgets": True, "foreground_exit_code": 0})

    def test_wrong_exit_duplicate_or_panic_fail_in_foreground_scope(self):
        for lines in (
            (LOAD, "[STDOUT] " + WITNESS, EXIT.replace("code=0", "code=1")),
            (LOAD, "[STDOUT] " + WITNESS, "[STDOUT] " + WITNESS, EXIT),
            (LOAD, "[STDOUT] " + WITNESS, "[SDK] PANIC: synthetic", EXIT),
            (LOAD, "[STDOUT] " + WITNESS, "[EXEC] loading /app/setup", EXIT),
            (LOAD, "[STDOUT] " + WITNESS, "[STDOUT] " + EXIT),
        ):
            with self.subTest(lines=lines), self.assertRaises(ValueError):
                verify_foreground("\n".join(lines))


if __name__ == "__main__":
    unittest.main()
