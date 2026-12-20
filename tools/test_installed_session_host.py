#!/usr/bin/env python3
"""Validate the guest acceptance driver's installed-image arguments without a VM."""

from contextlib import redirect_stderr, redirect_stdout
from io import StringIO
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

from install_disk import parse_args as parse_install_args
from test_installed_session import BOOT_LANES, boot, installed_options, parse_args


class InstalledArguments(unittest.TestCase):
    def test_v2_is_implicit_and_v3_is_explicit(self):
        required = ["--disk-root", "--installed-system-v1"]
        for version, expected in ((2, required), (3, [*required, "--data-fs-version", "3"])):
            with self.subTest(version=version):
                options = installed_options(version)
                self.assertEqual(options, expected)
                with patch.object(sys, "argv", ["install_disk.py", "private.img", *options]):
                    parsed = parse_install_args()
                self.assertTrue(parsed.disk_root)
                self.assertTrue(parsed.installed_system_v1)
                self.assertEqual(parsed.data_fs_version, version)

    def test_unknown_data_version_is_rejected(self):
        with self.assertRaisesRegex(ValueError, "unsupported test Data version"):
            installed_options(4)


class BootMatrix(unittest.TestCase):
    def test_default_selected_and_complete_matrix(self):
        self.assertEqual(parse_args([]).lanes, ("bios-ahci",))
        self.assertEqual(parse_args(["--lane", "uefi-ahci", "--lane", "bios-virtio"]).lanes,
                         ("uefi-ahci", "bios-virtio"))
        self.assertEqual(parse_args(["--matrix", "--data-fs-version", "2"]).lanes,
                         ("bios-ahci", "bios-virtio", "uefi-ahci", "uefi-virtio"))

    def test_repeated_lane_or_combining_matrix_with_lane_is_rejected(self):
        for args in (["--lane", "bios-virtio", "--lane", "bios-virtio"],
                     ["--matrix", "--lane", "uefi-ahci"]):
            with self.subTest(args=args), redirect_stderr(StringIO()), self.assertRaises(SystemExit) as error:
                parse_args(args)
            self.assertEqual(error.exception.code, 2)

    def test_actual_runner_argv_and_scene_parity_across_all_lanes(self):
        scenes = {
            "stock": dict(mode="stock", provisioning="provisioning complete"),
            "seed-reset-1": dict(mode="seed", provisioning="provisioning complete", reset=True),
            "readback-reset-2": dict(mode="verify-reset", provisioning="provisioning already complete", reset=True),
            "readback-2": dict(mode="verify", provisioning="provisioning already complete"),
            "explicit-rescue": dict(mode="rescue", reason="explicit-recovery"),
            "bad-layout": dict(mode="rescue", reason="system-layout"),
            "missing-init": dict(mode="rescue", reason="session-init-file"),
            "bad-init-elf": dict(mode="rescue", reason="session-init-elf"),
            "legacy": dict(mode="legacy"),
        }
        result = {"host_reset": "host-qmp-system-reset", "commands": [
            {"command": command, "serial_output": "[STDOUT] 413\n[STDOUT] 701\n"}
            for command in ("calc", "exec /app/calc")
        ]}
        with tempfile.TemporaryDirectory() as workdir:
            folder = Path(workdir)
            image = folder / "private.img"
            image.touch()
            for scene, kwargs in scenes.items():
                baseline = None
                for lane in BOOT_LANES:
                    with self.subTest(scene=scene, lane=lane), redirect_stdout(StringIO()):
                        logdir = folder / f"{scene}-{lane}"
                        with patch("test_installed_session.subprocess.run",
                                   return_value=subprocess.CompletedProcess([], 0, json.dumps(result), "")) as runner:
                            boot(logdir, image, "tcg", lane, **kwargs)
                        argv = runner.call_args.args[0]
                        firmware, bus = lane.split("-")
                        self.assertEqual(argv[argv.index("--disk-bus") + 1], bus)
                        self.assertEqual("--uefi" in argv, firmware == "uefi")
                        manifest = json.loads((logdir / "markers.json").read_text(encoding="utf-8"))
                        markers = manifest["required"]
                        markers.remove(f"[BOOT] firmware={firmware.upper()}")
                        policy = manifest["run"], markers, manifest["forbidden"]
                        if baseline is None:
                            baseline = policy
                        else:
                            self.assertEqual(policy, baseline)


if __name__ == "__main__":
    unittest.main()
