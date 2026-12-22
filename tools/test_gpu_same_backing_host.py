#!/usr/bin/env python3
"""Exercise the same-backing oracles without spawning QEMU."""

import hashlib
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from test_gpu_same_backing import (
    A, APP, B, BACKEND, CLEAN, CONTROL, DWM_FIXTURE, EXIT, FRAMES, FULL, OK,
    PATCH, PATCH_COLOR, PRIVATE_CONFIG, PRIVATE_CONTRACT, READY, RETIRE, ROOT, STAGES,
    check_private_run, inspect_private_dwm, manifest, verify_guest, verify_pixels,
    verify_private_payload, verify_trace,
)


def recorded_trace(patch_resource=9, patch_rectangle=PATCH, patch_switch=False):
    def capture(name):
        return [f"qmp_enter_screendump {json.dumps({'filename': f'/tmp/virtio/{name}.ppm'})}",
                "qmp_exit_screendump 1"]

    def commands(resource, rect, switch):
        x, y, w, h = rect
        scanout = f"virtio_gpu_cmd_set_scanout id 0, res {resource:#x}, w {FULL[2]}, h {FULL[3]}, x 0, y 0"
        return ([scanout] if switch else []) + [
            f"virtio_gpu_cmd_res_xfer_toh_2d res {resource:#x}",
            f"virtio_gpu_cmd_res_flush res {resource:#x}, w {w}, h {h}, x {x}, y {y}",
        ]

    return "\n".join(capture("a-full") + commands(10, FULL, True) + capture("b-full")
                     + commands(9, CONTROL, True) + capture("a-control")
                     + commands(patch_resource, patch_rectangle, patch_switch) + capture("a-patch"))


def serial():
    return "\n".join([BACKEND, f"root@dunit:~# {READY}",
                      *(f"[STDOUT] {marker}" for _, marker, _ in STAGES),
                      f"[STDOUT] {RETIRE}", f"[STDOUT] {OK}", EXIT, CLEAN])


class SameBackingFixture(unittest.TestCase):
    def test_exact_pixel_oracle_catches_outside_patch_and_early_update(self):
        width, height, rect = 7, 5, (2, 1, 3, 2)
        base = A * (width * height)
        changed = (A * width + (A * 2 + PATCH_COLOR * 3 + A * 2) * 2 + A * (width * 2))
        pixels = {"a-full": base, "b-full": B * (width * height), "a-control": base, "a-patch": changed}
        verify_pixels(pixels, width, height, rect)
        for name, bad in (("a-control", changed), ("b-full", base), ("a-patch", base),
                          ("a-patch", PATCH_COLOR + changed[3:])):
            with self.subTest(name=name), self.assertRaisesRegex(ValueError, "exact framebuffer"):
                verify_pixels({**pixels, name: bad}, width, height, rect)

    def test_trace_requires_same_active_resource_and_only_the_expected_patch(self):
        evidence = verify_trace(recorded_trace(), "virtio")
        self.assertEqual(evidence["control_and_patch_resource"], "0x9")
        self.assertEqual(evidence["patch_set_scanout_commands"], 0)
        for bad in (recorded_trace(patch_resource=10), recorded_trace(patch_rectangle=FULL),
                    recorded_trace(patch_switch=True),
                    recorded_trace().replace("qmp_exit_screendump 1", "qmp_exit_screendump 0", 1),
                    recorded_trace().replace("qmp_enter_screendump", "other", 1),
                    recorded_trace().replace("a-control.ppm", "a-full.ppm"),
                    recorded_trace().replace("virtio_gpu_cmd_res_flush res 0x9, w 160", "virtio_gpu_cmd_res_flush res 0x8, w 160")):
            with self.assertRaises(ValueError):
                verify_trace(bad, "virtio")

    def test_all_guest_captures_are_fenced_before_the_next_ack(self):
        contract = manifest(Path("/tmp/proof/virtio"))
        actions = next(iter(contract["run"]["command_actions"].values()))
        for i, (name, marker, ack) in enumerate(STAGES):
            steps = actions[i * 3:i * 3 + 3]
            self.assertEqual(steps[0]["wait_marker"], marker)
            self.assertEqual(steps[1]["execute"], "screendump")
            self.assertEqual(Path(steps[1]["arguments"]["filename"]).stem, name)
            self.assertEqual(steps[2]["arguments"]["keys"][0]["data"], ack)
        self.assertEqual(len({ack for _, _, ack in STAGES}), len(FRAMES))
        self.assertEqual(contract["run"]["config"], "limine_test_terminal.conf")
        self.assertEqual(manifest(Path("/tmp/proof/virtio"), private_dwm=True)["run"]["config"], PRIVATE_CONFIG)

    def test_rejects_missing_or_duplicate_fences_and_early_retirement(self):
        text = serial()
        verify_guest(text)
        for old, new in ((RETIRE, "not retired"), (RETIRE, RETIRE + "\n" + RETIRE),
                         (STAGES[3][1], "not fenced"), (STAGES[3][1], RETIRE),
                         (EXIT, EXIT.replace("code=0", "code=1")), (CLEAN, "no cleanup")):
            with self.subTest(old=old), self.assertRaises(ValueError):
                verify_guest(text.replace(old, new))

    def test_private_dwm_strips_only_the_two_known_test_app_paths_for_stock_validation(self):
        fixture = b"pinned low-level fixture"
        native = {"/app/gui_server": b"desktop", "/system/share/dunit-image.json": b"stock metadata"}
        both = {**native, APP: fixture, f"/app/{DWM_FIXTURE}": b"private desktop scene"}
        digest = hashlib.sha256(fixture).hexdigest()
        with (patch("test_gpu_same_backing.check") as validate_elf,
              patch("test_gpu_same_backing.verify_entries") as validate_entries):
            self.assertEqual(verify_private_payload(both, digest), hashlib.sha256(b"private desktop scene").hexdigest())
            self.assertEqual(validate_elf.call_count, 2)
            validate_entries.assert_called_once_with(native, "dwm")
            with self.assertRaisesRegex(ValueError, "wrong same-backing fixture ELF"):
                verify_private_payload(both, "0" * 64)
            with self.assertRaisesRegex(ValueError, "missing private DWM fixture app"):
                verify_private_payload({**native, APP: fixture}, digest)

    def test_private_dwm_inspection_requires_exact_sdk_terminal_config(self):
        config = (ROOT / PRIVATE_CONFIG).read_bytes()
        expected = ("a" * 64, "b" * 64)
        signature = {"profile": "dwm", "iso_sha256": expected[0], "fixture_sha256": expected[1],
                     "initrd_sha256": "c" * 64, "desktop_fixture_sha256": "e" * 64,
                     "boot_config_sha256": hashlib.sha256(config).hexdigest()}

        def extract(argv, **kwargs):
            self.assertEqual(argv[-2], "/boot/limine/limine.conf")
            Path(argv[-1]).write_bytes(config)

        with (patch("test_gpu_same_backing.load_release_archive", return_value=({}, "c" * 64)) as load,
              patch("test_gpu_same_backing.verify_private_payload", return_value="e" * 64),
              patch("test_gpu_same_backing.subprocess.run", side_effect=extract)):
            self.assertEqual(inspect_private_dwm(Path("supplied.iso"), expected), signature)
            load.assert_called_once_with(Path("supplied.iso"), expected[0], "/boot/root-archive.bin")
            config = b"not the pinned SDK terminal boot config"
            with self.assertRaisesRegex(ValueError, "wrong private DWM SDK terminal boot config"):
                inspect_private_dwm(Path("supplied.iso"), expected)

    def test_private_dwm_replay_requires_receipt_exact_device_and_firmware(self):
        expected = ("a" * 64, "b" * 64)
        sha = hashlib.sha256((ROOT / PRIVATE_CONFIG).read_bytes()).hexdigest()
        receipt = {"profile": "dwm", "iso_sha256": expected[0], "fixture_sha256": expected[1],
                   "initrd_sha256": "c" * 64, "desktop_fixture_sha256": "e" * 64, "boot_config_sha256": sha}
        guest = {"qemu_command": ["qemu", "-vga", "none", "-device", "virtio-vga,xres=1920,yres=1080"],
                 "emulator_vcpus": 4, "kernel_online_cpus": 4, "dispatch_cpus": 4}
        with tempfile.TemporaryDirectory() as temporary:
            folder = Path(temporary)
            (folder / PRIVATE_CONTRACT).write_text(json.dumps(receipt))
            self.assertEqual(check_private_run(folder, expected, expected[0], guest, "[BOOT] firmware=UEFI"), receipt)
            with self.assertRaisesRegex(ValueError, "not bound"):
                check_private_run(folder, expected, "d" * 64, guest, "[BOOT] firmware=UEFI")
            with self.assertRaisesRegex(ValueError, "device or CPU topology"):
                check_private_run(folder, expected, expected[0], guest, "[BOOT] firmware=BIOS")
            guest["qemu_command"][-1] = "virtio-gpu-pci"
            with self.assertRaisesRegex(ValueError, "device or CPU topology"):
                check_private_run(folder, expected, expected[0], guest, "[BOOT] firmware=UEFI")


if __name__ == "__main__":
    unittest.main()
