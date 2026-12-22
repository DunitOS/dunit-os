#!/usr/bin/env python3
"""Exercise the DWM scene's exact frame and qualification gates without a VM."""
import json
import tempfile
import tomllib
from pathlib import Path
import unittest
from unittest.mock import patch

from test_dwm_scanout_scene import (
    APP_EXIT, APP_PRESENT, FRAMES, HEIGHT, MARK, PATCH, PATCH_RGB, PROMOTED, SOURCE,
    WIDTH, WITNESSES, expected, marker_contract, mask_pointer, ppm, software_cursor_moved,
    verify_client_lifecycle, verify_dual, verify_frames, verify_run_receipt,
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


def lifecycle_serial():
    witnesses = [f"[STDOUT] {MARK} {marker}" for marker in WITNESSES]
    return "\n".join([
        witnesses[0], f"[STDOUT] {APP_PRESENT}", *witnesses[1:],
        "[PROCESS-RUN] exited pid=5 code=0", "[WAIT] pid=5 kind=0 code=0",
        f"[STDOUT] {APP_EXIT}", "[STDOUT] gui_server: reaped client pid=5 clients=0 (spawn slot freed)",
    ])


def recorded_run(digest="a" * 64, size=1):
    return {"image": {"sha256": digest, "profile": "dwm", "bytes": size},
            "result": {"ok": True, "missing": [], "forbidden": []}}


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
        exit_wait = a.index({"wait_marker": APP_EXIT, "timeout": 60})
        closed_frame = next(i for i, step in enumerate(a) if "closed.ppm" in str(step))
        self.assertLess(exit_wait, closed_frame)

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

    def test_scene_lifecycle_binds_app_exit_wait_and_zero_client_reap(self):
        serial = lifecycle_serial()
        self.assertEqual(verify_client_lifecycle(serial), {
            "status": "passed", "exit_code": 0, "clients_remaining": 0,
        })
        for before, after in (
                (APP_PRESENT, APP_PRESENT + "_decoy"),
                (APP_EXIT, APP_EXIT.replace("code=0", "code=4")),
                (APP_EXIT, APP_EXIT + "\n[STDOUT] " + APP_EXIT),
                ("[WAIT] pid=5", "[WAIT] pid=9"),
                ("[WAIT] pid=5", "[STDOUT] [WAIT] pid=5"),
                ("[PROCESS-RUN] exited pid=5", "[PROCESS-RUN] exited pid=9"),
                ("reaped client pid=5", "reaped client pid=8"),
                ("clients=0", "clients=1"),
                (WITNESSES[-2], WITNESSES[-1]),
                (WITNESSES[-1], WITNESSES[-2])):
            with self.subTest(before=before, after=after), self.assertRaises(ValueError):
                verify_client_lifecycle(serial.replace(before, after))

    def test_diagnostic_replay_rejects_bad_receipts_even_in_characterization(self):
        self.assertEqual(verify_run_receipt(recorded_run(size=1024)), 1024)
        for result in (None, {}, {"ok": 1, "missing": [], "forbidden": []},
                       {"ok": True, "missing": ["expected"], "forbidden": []},
                       {"ok": True, "missing": [], "forbidden": ["fault"]}):
            with self.subTest(result=result), self.assertRaisesRegex(ValueError, "marker verdict"):
                verify_run_receipt({**recorded_run(), "result": result})

        data = images()
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            for backend in ("bochs", "virtio"):
                lane = root / backend
                lane.mkdir()
                contract = marker_contract(lane, backend, False)
                boundaries = [line for line in contract["required"] if not line.startswith(MARK)
                              and "reaped client" not in line]
                (lane / "qemu-serial.full.log").write_text("\n".join(boundaries + [lifecycle_serial()]))
                (lane / "qemu.json").write_text(json.dumps(recorded_run(size=1 if backend == "bochs" else 2)))
            work = {"qualification": "passed", "open": [], "same_backing_partial": {"observed": False}}
            with (patch("test_dwm_scanout_scene.ppm", side_effect=lambda path: data[path.stem]),
                  patch("test_dwm_scanout_scene.work_platform", return_value=("tcg", "UEFI")),
                  patch("test_dwm_scanout_scene.work_evidence", return_value=work),
                  patch("test_dwm_scanout_scene.software_cursor_moved", return_value=True)):
                with self.assertRaisesRegex(ValueError, "ISO sizes do not match"):
                    verify_dual(root, characterize=True, scanout_diagnostics=True)
                (root / "virtio/qemu.json").write_text(json.dumps(recorded_run()))
                report = verify_dual(root, characterize=True, scanout_diagnostics=True)
                self.assertEqual(report["backends"]["virtio"]["client_lifecycle"]["clients_remaining"], 0)
                self.assertIn("not measured", report["last_dma_reader"]["status"])
                self.assertFalse(report["scanout_work_qualified"])
                malformed = root / "virtio/qemu-serial.full.log"
                malformed.write_text(malformed.read_text().replace(APP_EXIT, APP_EXIT.replace("code=0", "code=1")))
                with self.assertRaisesRegex(ValueError, "clean fixture exit"):
                    verify_dual(root, characterize=True, scanout_diagnostics=True)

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
