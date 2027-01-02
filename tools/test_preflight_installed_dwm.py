#!/usr/bin/env python3
"""Read-only installed DWM preflight fixtures, including real stock assets."""

import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

from image_profile import ROOT, load_profile
from preflight_installed_dwm import DEFAULT_CONFIG, PROFILE_SOURCE, plan
from test_installed_system_image import static_elf


class StockPreflight(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.profile = load_profile("dwm")
        cls.report = plan(ROOT, cls.profile)

    def test_exact_input_fingerprints_and_every_stock_role_accounted_for(self):
        r = self.report
        paths = {row["target"]: row for row in r["placements"]}
        known = {row["source"] for row in r["placements"] + r["deferred"]}
        self.assertFalse(r["deployable"])
        self.assertEqual(list(paths), sorted(paths))
        for name in ("apps", "c_apps", "libexec"):
            self.assertTrue({f"build/userspace/{item}" for item in self.profile[name]}.issubset(known))
        for pattern in self.profile["assets"]:
            self.assertTrue({str(p.relative_to(ROOT)) for p in (ROOT / "assets").glob(pattern)
                             if p.is_file()}.issubset(known))
        for name, metadata in r["stock_inputs"].items():
            self.assertEqual(metadata["sha256"], hashlib.sha256((ROOT / name).read_bytes()).hexdigest())
        self.assertEqual(paths["/system/share/dwm/default.toml"]["live_paths"],
                         ["/assets/dwm/default.toml", "/system/share/dwm/default.toml"])
        self.assertEqual(paths["/system/share/dwm/scripts/frost.lua"]["bytes"], 0)
        self.assertTrue(all(path.startswith(("/apps/", "/system/")) for path in paths))
        self.assertFalse(any(path.startswith(("/system/boot-services/", "/system/services/")) for path in paths))
        self.assertIn("/apps/gui_reader/bin/gui_reader", paths)
        self.assertIn("/system/bin/gui_server", paths)
        self.assertIn("/system/bin/pbc", paths)
        self.assertNotIn("/system/libexec/netd", paths)

    def test_stock_exceeds_both_layouts_before_optional_program_fingerprints(self):
        b = self.report["budget"]
        self.assertEqual(b["partition_mib"], 32)
        self.assertGreater(b["projected_nodes"], 64)
        self.assertLessEqual(b["projected_nodes"], 1024)
        self.assertTrue(b["unmeasured_targets"])
        self.assertEqual(b["versions"]["2"]["status"], "over-limit")
        self.assertEqual(b["versions"]["3"]["status"], "over-limit")
        self.assertGreater(b["versions"]["3"]["known_overage_blocks"], 0)

    def test_cli_is_deterministic(self):
        output = subprocess.check_output([sys.executable, "tools/preflight_installed_dwm.py"], cwd=ROOT)
        self.assertEqual(json.loads(output), self.report)


class PlanValidation(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(prefix="installed-dwm-preflight-")
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        self.profile = {
            "name": "dwm", "desktop": True,
            "apps": ["init", "gui_server", "gui_demo"], "c_apps": ["play"],
            "libexec": ["netd"], "assets": ["dwm/**/*", "fonts/**/*", "exec-path"],
            "services": ["gui-server.toml"], "boot_services": ["netd.toml"],
        }
        self.sync_profile()
        self.write(DEFAULT_CONFIG, b'''[application.gui_demo]
name = "Example"
[dock]
entries = ["gui_demo"]
[launcher]
entries = ["gui_demo"]
[startup]
entries = []
[desktop]
font = "/assets/fonts/test.ttf"
''')
        self.write("assets/exec-path", b"/app\n")
        self.write("assets/fonts/test.ttf", b"font payload")
        self.write("assets/network/defaults.toml", b"dhcp = true\n")
        self.write("services/gui-server.toml", b"exec = '/app/gui_server'\n")
        self.write("services/boot/netd.toml", b"exec = '/system/libexec/netd'\n")
        self.write("abi/rights.abi", b"0 READ\n")

    def write(self, name, data):
        file = self.root / name
        file.parent.mkdir(parents=True, exist_ok=True)
        file.write_bytes(data)
        return file

    def sync_profile(self):
        self.write(PROFILE_SOURCE, json.dumps(self.profile).encode())

    def add_programs(self):
        for key in ("apps", "c_apps", "libexec"):
            for name in self.profile[key]:
                self.write(f"output/{name}", static_elf(name))
        return self.root / "output"

    def test_incomplete_cost_is_not_a_fit_but_verified_programs_are_counted(self):
        report = plan(self.root, self.profile)
        known = report["budget"]
        self.assertEqual(known["versions"]["3"]["status"], "unknown")
        self.assertEqual(len(known["unmeasured_targets"]), 4)
        complete = plan(self.root, self.profile, self.add_programs())["budget"]
        self.assertEqual(complete["versions"]["3"]["status"], "fits-projection")
        self.assertEqual(complete["unmeasured_targets"], [])
        self.assertEqual(complete["known_payload_blocks"], known["known_payload_blocks"] + 4)

    def test_missing_or_unexpected_program_input_is_not_silently_counted(self):
        binaries = self.add_programs()
        (binaries / "play").unlink()
        with self.assertRaisesRegex(ValueError, "missing.*play"):
            plan(self.root, self.profile, binaries)
        self.write("output/play", b"not an ELF")
        with self.assertRaisesRegex(ValueError, "invalid built static DWM program play"):
            plan(self.root, self.profile, binaries)

    def test_duplicate_roles_and_asset_patterns_and_target_collision_fail(self):
        original = self.profile.copy()
        self.profile["libexec"] = ["gui_demo"]
        self.sync_profile()
        with self.assertRaisesRegex(ValueError, "duplicate stock role"):
            plan(self.root, self.profile)
        self.profile = original.copy()
        self.profile["assets"] = [*original["assets"], "fonts/*"]
        self.sync_profile()
        with self.assertRaisesRegex(ValueError, "duplicate stock asset selection"):
            plan(self.root, self.profile)
        self.profile = original.copy()
        self.profile["assets"] = [*original["assets"], "dunit/**/*"]
        self.sync_profile()
        self.write("assets/dunit/apps/gui_demo/dunit.toml", b"collision")
        self.write("userspace/system_apps/gui_demo/dunit.toml", b'''schema_version = 1
[application]
id = "gui_demo"
name = "Example"
kind = "gui"
binary = "gui_demo"
icon = "/assets/fonts/test.ttf"
capabilities = []
''')
        with self.assertRaisesRegex(ValueError, "duplicate installed destination"):
            plan(self.root, self.profile)

    def test_missing_pattern_symlink_and_default_asset_are_rejected(self):
        (self.root / "assets/fonts/test.ttf").unlink()
        with self.assertRaisesRegex(ValueError, "matched no files"):
            plan(self.root, self.profile)
        (self.root / "assets/fonts/test.ttf").symlink_to(self.root / DEFAULT_CONFIG)
        with self.assertRaisesRegex(ValueError, "symlink or escaping stock source"):
            plan(self.root, self.profile)
        (self.root / "assets/fonts/test.ttf").unlink()
        self.write("assets/fonts/other.ttf", b"not the referenced resource")
        with self.assertRaisesRegex(ValueError, "unmapped stock DWM default resource"):
            plan(self.root, self.profile)

    def test_duplicate_profile_field_is_not_hidden_by_json_decoding(self):
        config = json.dumps(self.profile)
        self.write(PROFILE_SOURCE, ('{"name":"other",' + config[1:]).encode())
        with self.assertRaisesRegex(ValueError, "duplicate stock profile field"):
            plan(self.root, self.profile)

    def test_edited_profile_cannot_be_reported_as_exact_stock(self):
        changed = {**self.profile, "libexec": []}
        with self.assertRaisesRegex(ValueError, "exact stock DWM profile"):
            plan(self.root, changed)


if __name__ == "__main__":
    unittest.main()
