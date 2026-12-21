#!/usr/bin/env python3
"""Exercise the DWM scene's exact frame and qualification gates without a VM."""
import json
import tempfile
import tomllib
from pathlib import Path
import unittest
from unittest.mock import patch

from test_dwm_scanout_scene import (
    FRAMES, HEIGHT, PATCH, PATCH_RGB, PROMOTED, SOURCE, WIDTH, expected, marker_contract,
    mask_pointer, ppm, software_cursor_moved, verify_dual, verify_frames,
)


def images():
    baseline = expected()
    overlay = bytearray(baseline)
    overlay[0:3] = bytes.fromhex("ff00ff")  # outside either cursor mask
    windowed = bytes(len(baseline))
    return {
        "windowed": windowed, "fullscreen": baseline, "pointer": baseline,
        "overlay": bytes(overlay), "dismissed": baseline, "scrolled": expected(scrolled=True),
        "restored": windowed, "closed": bytes([0x42]) * len(baseline),
    }


class SceneContract(unittest.TestCase):
    def test_strict_path_gate_and_nonmoving_cursor_sequence(self):
        virtio = marker_contract(Path("/tmp/scene-virtio"), "virtio", True)
        bochs = marker_contract(Path("/tmp/scene-bochs"), "bochs", True)
        self.assertIn({"wait_marker": PROMOTED, "timeout": 60}, virtio["run"]["actions"])
        self.assertIn(PROMOTED, bochs["forbidden"])
        a = virtio["run"]["actions"]
        self.assertEqual(tuple(Path(x["arguments"]["filename"]).stem for x in a
                               if x.get("execute") == "screendump"), FRAMES)
        i = next(i for i, x in enumerate(a) if "fullscreen.ppm" in str(x))
        j = next(i for i, x in enumerate(a) if "pointer.ppm" in str(x))
        events = [event for step in a[i + 1:j] for event in step.get("arguments", {}).get("events", [])]
        self.assertGreaterEqual(len(events), 24)
        self.assertEqual({event["type"] for event in events}, {"abs"})

    def test_private_scene_disables_animated_widgets_without_relaxing_pixels(self):
        document = tomllib.loads(SOURCE.with_suffix(".toml").read_text())
        self.assertEqual(document["widgets"], {"enabled": False})
        for backend in ("bochs", "virtio"):
            self.assertIn("gui_server: widgets enabled=0", marker_contract(Path("/tmp/scene"), backend, True)["required"])
        data = images()
        verify_frames(data)
        # Both a restored app pixel and the former clock glyph remain exact.
        for x, y in ((10, 10), (1806, 40)):
            corrupt = bytearray(data["restored"])
            corrupt[(y * WIDTH + x) * 3] ^= 0x80
            with self.assertRaisesRegex(ValueError, "restore did not recover"):
                verify_frames({**data, "restored": bytes(corrupt)})

    def test_fullscreen_patch_is_real_and_a_single_wrong_pixel_fails(self):
        data = images()
        verify_frames(data)
        x, y, w, h = PATCH
        changed = [(9, 9), (x, y), (x + w - 1, y + h - 1)]
        for col, row in changed:
            pos = (row * WIDTH + col) * 3
            if row >= y:
                self.assertEqual(data["scrolled"][pos:pos + 3], PATCH_RGB)
            corrupt = bytearray(data["scrolled"])
            corrupt[pos] ^= 0x80
            with self.assertRaisesRegex(ValueError, "only the expected"):
                verify_frames({**data, "scrolled": bytes(corrupt)})
        with self.assertRaisesRegex(ValueError, "no visible"):
            verify_frames({**data, "overlay": data["fullscreen"]})

    def test_expected_no_promotion_is_only_allowed_in_characterization(self):
        data = images()
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            for backend in ("bochs", "virtio"):
                (root / backend).mkdir()
                markers = marker_contract(root / backend, backend, False)
                (root / backend / "qemu-serial.full.log").write_text("\n".join(markers["required"]))
                (root / backend / "qemu.json").write_text(json.dumps({"image": {"sha256": "a" * 64}}))
            with patch("test_dwm_scanout_scene.ppm", side_effect=lambda path: data[path.stem]):
                with self.assertRaisesRegex(ValueError, "promotion not witnessed"):
                    verify_dual(root)
                self.assertFalse(verify_dual(root, characterize=True)["backends"]["virtio"]["promoted"])
                with (root / "virtio/qemu-serial.full.log").open("a") as log:
                    log.write("\n" + PROMOTED + "\n")
                self.assertTrue(verify_dual(root)["backends"]["virtio"]["promoted"])
                (root / "virtio/qemu.json").write_text(json.dumps({"image": {"sha256": "b" * 64}}))
                with self.assertRaisesRegex(ValueError, "same fixture ISO"):
                    verify_dual(root)

    def test_unmasked_bochs_cursor_oracle_requires_both_old_and_new_positions(self):
        initial, after = bytearray(bytes.fromhex("244466") * (WIDTH * HEIGHT)), bytearray()
        after.extend(initial)
        old = (260 * WIDTH + 300) * 3
        new = (300 * WIDTH + 430) * 3
        initial[old:old + 3] = bytes.fromhex("ff0000")
        after[new:new + 3] = bytes.fromhex("ff0000")
        self.assertTrue(software_cursor_moved(initial, after))
        self.assertFalse(software_cursor_moved(initial, initial))
        after[new:new + 3] = bytes.fromhex("00ff00")
        self.assertFalse(software_cursor_moved(initial, after))
        after[new:new + 3] = bytes.fromhex("ff0000")
        after[old:old + 3] = bytes.fromhex("ff0000")
        self.assertFalse(software_cursor_moved(initial, after))

    def test_ppm_is_binary_and_cursor_mask_is_predeclared(self):
        with tempfile.TemporaryDirectory() as folder:
            image = Path(folder) / "pixels.ppm"
            pixels = bytes([0x0a, 0x20, 0]) * 2
            image.write_bytes(b"P6\n2 1\n255\n" + pixels)
            self.assertEqual(ppm(image, 2, 1), pixels)
            image.write_bytes(b"P6\n2 1\n255\n" + pixels[:4])
            with self.assertRaisesRegex(ValueError, "incomplete"):
                ppm(image, 2, 1)
        image = bytes([0xff]) * (100 * 100 * 3)
        masked = mask_pointer(image, 100, 100, ((10, 10),))
        self.assertEqual(masked[:3], b"\xff" * 3)
        self.assertEqual(masked[(20 * 100 + 10) * 3:(20 * 100 + 11) * 3], bytes(3))


if __name__ == "__main__":
    unittest.main()
