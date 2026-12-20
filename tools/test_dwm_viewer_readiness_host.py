#!/usr/bin/env python3
"""Check that the viewer's one developer startup argument cannot leak into release configuration."""
import json
from pathlib import Path
import tomllib
import unittest

from test_dwm_release_network import (
    ROOT, VIEWER_ABSENT, VIEWER_CLOSE, VIEWER_DENIAL, VIEWER_STATE, manifest, verify_viewer, viewer_launcher_index,
)

DEVELOPER_ARG = "--open-url=https://https.du.net.test/viewer"


class ViewerReleaseProof(unittest.TestCase):
    def test_release_desktops_are_inert_and_only_overlay_gets_the_explicit_argument(self):
        for config in (ROOT / "assets/dwm").rglob("*.toml"):
            with self.subTest(config=config):
                # Some developer parser fixtures are deliberately bad TOML.
                # Any production entry in a valid document must remain inert.
                source = config.read_text(encoding="utf-8")
                self.assertNotIn(DEVELOPER_ARG, source)
                try:
                    document = tomllib.loads(source)
                except tomllib.TOMLDecodeError:
                    if config == ROOT / "assets/dwm/default.toml":
                        raise
                    continue
                self.assertFalse(document.get("application", {}).get("gui_browser", {}).get("arguments"))
                self.assertNotIn("gui_browser", document.get("startup", {}).get("entries", []))
        fixture = tomllib.loads((ROOT / "tests/fixtures/net-browser/system/share/dwm/default.toml").read_text())
        self.assertEqual(fixture["application"]["gui_browser"]["arguments"], [DEVELOPER_ARG])
        self.assertIn("gui_browser", fixture["startup"]["entries"])
        marker_plan = json.loads((ROOT / "tools/net_browser_markers.json").read_text())
        self.assertIn("[GUI-BROWSER] HTTPS shared-buffer response rendered", marker_plan["required"])

    def test_developer_suite_awaits_a_painted_response_before_shutdown(self):
        plan = json.loads((ROOT / "tools/net_browser_markers.json").read_text())
        self.assertEqual([step["wait_marker"] for step in plan["run"]["actions"]], [
            "[NET-BROWSER] complete",
            "[GUI-BROWSER] surface presented OK",
            "[GUI-BROWSER] HTTPS shared-buffer response rendered",
            "gui_server: desktop ready",
        ])
        self.assertIn("[GUI-BROWSER] HTTPS shared-buffer response rendered", plan["required"])
        self.assertIn("[GUI-BROWSER] FAIL", plan["forbidden"])

    def test_stock_inventory_has_exact_normal_launch_and_rejects_broker_or_fixture_data(self):
        config = (ROOT / "assets/dwm/default.toml").read_bytes()
        files = {"/app/gui_browser": b"viewer", "/system/share/dwm/default.toml": config}
        self.assertEqual(viewer_launcher_index(files),
                         tomllib.loads(config.decode())["launcher"]["entries"].index("gui_browser"))
        for path in VIEWER_ABSENT:
            with self.subTest(path=path), self.assertRaises(RuntimeError):
                viewer_launcher_index({**files, path: b"not stock"})
        bad = config.replace(b'label = "WEB"', f'label = "WEB"\narguments = ["{DEVELOPER_ARG}"]'.encode())
        self.assertNotEqual(bad, config)
        with self.assertRaises(RuntimeError):
            viewer_launcher_index({**files, "/system/share/dwm/default.toml": bad})

    def test_gate_requires_exact_public_state_and_two_clean_closures(self):
        serial = "\n".join([VIEWER_DENIAL, VIEWER_STATE, VIEWER_CLOSE] * 2)
        verify_viewer(serial)
        for wrong in (serial.replace("startup_request=0", "startup_request=1", 1),
                      serial.replace("catalog-absent", "endpoint-absent", 1),
                      serial.replace(VIEWER_CLOSE, "process stopped", 1),
                      serial.replace(VIEWER_DENIAL, "renderer verdict missing", 1),
                      serial + "\n[GUI-BROWSER] HTTPS shared-buffer response rendered"):
            with self.subTest(wrong=wrong), self.assertRaises(RuntimeError):
                verify_viewer(wrong)
        actions = manifest(Path("/disposable"), "bios", "e1000", 8)["run"]["actions"]
        self.assertEqual([step["wait_marker"] for step in actions if step.get("wait_marker") == VIEWER_STATE],
                         [VIEWER_STATE, VIEWER_STATE])


if __name__ == "__main__":
    unittest.main()
