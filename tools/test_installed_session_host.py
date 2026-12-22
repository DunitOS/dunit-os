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

from install_disk import _dunitfs_geometry, format_dunitfs, parse_args as parse_install_args
from test_expanded_system_preview import EXACT_FLAGS, EXPECTED_PARTS, fixture_witness, require_late_witness
from test_installed_session import (
    BOOT_LANES, V3_WITNESS, V3_WITNESS_PATH, boot, corrupt_system_mirror,
    installed_options, parse_args, require_system_version,
)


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

    def test_system_and_data_versions_are_opted_in_independently(self):
        required = ["--disk-root", "--installed-system-v1"]
        for data in (2, 3):
            for system in (2, 3):
                with self.subTest(data=data, system=system):
                    flags = [*required]
                    if data == 3:
                        flags.extend(["--data-fs-version", "3"])
                    if system == 3:
                        flags.extend(["--system-fs-version", "3"])
                    self.assertEqual(installed_options(data, system), flags)
                    with patch.object(sys, "argv", ["install_disk.py", "private.img", *flags]):
                        parsed = parse_install_args()
                    self.assertEqual(parsed.data_fs_version, data)
                    self.assertEqual(parsed.system_fs_version, system)
        self.assertEqual(parse_args([]).system_fs_version, 2)
        self.assertEqual(parse_args(["--system-fs-version", "3"]).system_fs_version, 3)
        with self.assertRaisesRegex(ValueError, "unsupported test System version"):
            installed_options(2, 4)

    def test_expanded_preview_is_explicit_and_preserves_data_v2(self):
        with patch.object(sys, "argv", ["install_disk.py", "private.img", *EXACT_FLAGS]):
            parsed = parse_install_args()
        self.assertTrue(parsed.expanded_system_v1)
        self.assertTrue(parsed.installed_system_v1)
        self.assertFalse(parsed.installed_dwm_v1)
        self.assertEqual((parsed.image_size_mib, parsed.system_fs_version, parsed.data_fs_version),
                         (384, 3, 2))
        with tempfile.TemporaryDirectory() as workdir:
            image = Path(workdir) / "probe.img"
            with image.open("xb") as disk:
                disk.truncate(384 * 1024 * 1024)
            system = EXPECTED_PARTS[2]
            # An injected early file is not qualified merely because it has
            # the correct path and contents.
            format_dunitfs(image, *system, {V3_WITNESS_PATH: (V3_WITNESS + "\n").encode()}, version=3)
            with self.assertRaisesRegex(RuntimeError, "not beyond"):
                require_late_witness(image, system)
        self.assertEqual(fixture_witness({})[V3_WITNESS_PATH], (V3_WITNESS + "\n").encode())
        with self.assertRaisesRegex(RuntimeError, "overwrite"):
            fixture_witness({V3_WITNESS_PATH: b"existing production"})
        self.assertEqual(_dunitfs_geometry(EXPECTED_PARTS[2][1], 3)["data_start"], 1186)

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

    def test_v3_readback_requires_exact_shell_output_line(self):
        command = f"cat {V3_WITNESS_PATH}"
        with tempfile.TemporaryDirectory() as workdir, redirect_stdout(StringIO()):
            folder = Path(workdir)
            image = folder / "private.img"
            image.touch()
            for name, output in (("good", f"[STDOUT] {V3_WITNESS}\n"),
                                 ("bad", f"[STDOUT] {V3_WITNESS} unexpected\n")):
                logdir = folder / name
                result = {"commands": [{"command": command, "serial_output": output}]}
                with patch("test_installed_session.subprocess.run",
                           return_value=subprocess.CompletedProcess([], 0, json.dumps(result), "")):
                    kwargs = dict(mode="verify", provisioning="provisioning already complete", v3_asset=True)
                    if name == "good":
                        boot(logdir, image, "tcg", "bios-ahci", **kwargs)
                    else:
                        with self.assertRaisesRegex(RuntimeError, "exact witness bytes"):
                            boot(logdir, image, "tcg", "bios-ahci", **kwargs)
                markers = json.loads((logdir / "markers.json").read_text())
                self.assertIn(f"[STDOUT] {V3_WITNESS}", markers["required"])
                self.assertIn(command, markers["run"]["cmd"])

    def test_mirror_fault_changes_one_checksum_byte_and_rejects_alias(self):
        with tempfile.TemporaryDirectory() as workdir:
            folder = Path(workdir)
            image = folder / "private.img"
            header = b"DUNITFS3" + bytes(512 - 8)
            expected = bytes(512) + header * 2 + b"untouched"
            image.write_bytes(expected)
            require_system_version(image, (1, 2), 3)
            alias = folder / "alias.img"
            alias.symlink_to(image)
            with self.assertRaisesRegex(RuntimeError, "not a fresh regular"):
                corrupt_system_mirror(alias, (1, 2))
            self.assertEqual(image.read_bytes(), expected)
            corrupt_system_mirror(image, (1, 2))
            actual = bytearray(expected)
            actual[3 * 512 - 4] ^= 1
            self.assertEqual(image.read_bytes(), actual)
            with self.assertRaisesRegex(RuntimeError, "requested mirrored System version"):
                require_system_version(image, (1, 2), 3)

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
