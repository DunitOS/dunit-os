#!/usr/bin/env python3
"""Host regressions for QEMU trace dispatch evidence and phase anchors."""
from __future__ import annotations

import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from scanout_host_trace import (
    EVENTS, EVENTS_FILE, FRAMES, TRACE_FILE, evidence, marker_capture_directory, qemu_args, read_trace,
)


IMAGE = "a" * 64
RECTANGLE = (0, 0, 1920, 1080)
SCENE = {
    "image_sha256": IMAGE,
    "backends": {"virtio": {"scanout_work": {"scroll_rectangle": RECTANGLE}}},
}
XFER = "virtio_gpu_cmd_res_xfer_toh_2d res 0x2a"
FLUSH = "virtio_gpu_cmd_res_flush res 0x2a, w 1920, h 1080, x 0, y 0"
CURSOR = "virtio_gpu_update_cursor scanout 0, x 320, y 270, move, res 0x3"
CURSOR_MOVED = CURSOR.replace("x 320", "x 321")
FENCE = "virtio_gpu_fence_resp fence 0x5a"


def trace(lane, before=None, frames=FRAMES, atomic=False):
    events = []
    for index, frame in enumerate(frames):
        name = f".capture-{index:08x}-{frame}.ppm" if atomic else f"{frame}.ppm"
        events.extend((before or {}).get(frame, ()))
        events += [
            "qmp_enter_screendump " + json.dumps({"filename": f"/old runner/{lane}/{name}"}),
            "qmp_exit_screendump {} 1",
        ]
    return "\n".join(events) + "\n"


class HostTraceTest(unittest.TestCase):
    def setUp(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        for lane in ("bochs", "virtio"):
            folder = self.root / lane
            folder.mkdir()
            qemu_args(folder)
            (folder / "qemu.json").write_text(json.dumps({"image": {"sha256": IMAGE}}), encoding="utf-8")
        self.set_lane("bochs", trace("bochs"))
        self.set_lane("virtio", trace("virtio", {"pointer": [CURSOR, CURSOR_MOVED], "scrolled": [XFER, FLUSH, FENCE]}))

    def set_lane(self, lane, data):
        (self.root / lane / TRACE_FILE).write_text(data, encoding="ascii")

    def write_actions(self, lane, captures=FRAMES):
        path = self.root / lane / "markers.json"
        actions = [{"execute": "screendump", "arguments": {"filename": f"/old runner/{lane}/{frame}.ppm"}}
                   for frame in captures]
        path.write_text(json.dumps({"run": {"command_actions": {"setup": [], "fixture": actions}}}),
                        encoding="utf-8")
        return path

    def test_atomic_screendumps_bind_exact_original_paths_after_move(self):
        for lane in ("bochs", "virtio"):
            self.write_actions(lane)
        self.set_lane("bochs", trace("bochs", atomic=True))
        self.set_lane("virtio", trace("virtio", {"pointer": [CURSOR, CURSOR_MOVED],
                                               "scrolled": [XFER, FLUSH]}, atomic=True))
        self.assertEqual(evidence(self.root, SCENE)["qualification"], "passed")
        self.assertEqual(marker_capture_directory(self.root / "virtio", "virtio"),
                         Path("/old runner/virtio"))

    def test_atomic_rejects_collisions_wrong_location_order_and_failure(self):
        folder = self.root / "virtio"
        self.write_actions("virtio")
        bound = marker_capture_directory(folder, "virtio")
        good = trace("virtio", atomic=True)
        for bad in (
            good.replace("00000001-fullscreen", "00000000-fullscreen"),
            good.replace("00000001-fullscreen", "0000001-fullscreen"),
            good.replace("00000001-fullscreen", "00000001-pointer"),
            good.replace("/old runner/virtio/.capture-00000001", "/another/virtio/.capture-00000001"),
            good.replace("/old runner/virtio/.capture-00000001", "/old runner/bochs/.capture-00000001"),
            good.replace("qmp_exit_screendump {} 1", "qmp_exit_screendump {} 0", 1),
            "\n".join(good.splitlines()[:-2]),
        ):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                read_trace(bad, "virtio", capture_directory=bound)
        with self.assertRaisesRegex(ValueError, "unbound"):
            read_trace(good, "virtio")

    def test_atomic_rejects_wrong_or_missing_captured_actions(self):
        folder = self.root / "virtio"
        for captures in (FRAMES[:-1], FRAMES[:1] * len(FRAMES), (FRAMES[1], FRAMES[0], *FRAMES[2:])):
            with self.subTest(captures=captures), self.assertRaisesRegex(ValueError, "screenshot action"):
                self.write_actions("virtio", captures)
                marker_capture_directory(folder, "virtio")

    def test_exact_capture_intervals_and_resource_order(self):
        report = evidence(self.root, SCENE)
        self.assertEqual(report["qualification"], "passed")
        self.assertIn("transfer rectangle and bytes", report["unmeasured"])
        self.assertEqual(report["lanes"]["bochs"]["total"]["resource_flush"], 0)
        phases = report["lanes"]["virtio"]["phases"]
        self.assertEqual(phases["pointer_only"]["distinct_cursor_positions"], 2)
        self.assertEqual(phases["pointer_only"]["resource_flush"], 0)
        self.assertEqual(phases["scroll"]["transferred_then_flushed_resources"], ["0x2a"])
        self.assertEqual(phases["scroll"]["flushes"][0]["rectangle"], RECTANGLE)
        self.assertEqual(phases["scroll"]["fence_response"], 1)

    def test_cursor_window_rejects_dispatch_even_if_scroll_matches(self):
        self.set_lane("virtio", trace("virtio", {"pointer": [CURSOR, CURSOR_MOVED, XFER], "scrolled": [XFER, FLUSH]}))
        with self.assertRaisesRegex(ValueError, "pointer window"):
            evidence(self.root, SCENE)
        self.assertEqual(evidence(self.root, SCENE, characterize=True)["qualification"], "open")

    def test_scroll_requires_matching_resource_rectangle_and_order(self):
        for records in (
            [FLUSH, XFER],
            [XFER, FLUSH.replace("0x2a", "0x2b")],
            [XFER, FLUSH.replace("w 1920", "w 160")],
            [XFER, FLUSH, XFER, FLUSH],
        ):
            with self.subTest(records=records):
                self.set_lane("virtio", trace("virtio", {"pointer": [CURSOR, CURSOR_MOVED], "scrolled": records}))
                with self.assertRaisesRegex(ValueError, "unambiguous"):
                    evidence(self.root, SCENE)

    def test_missing_failed_duplicate_or_wrong_lane_anchors_are_fatal(self):
        complete = trace("virtio")
        for data in (
            complete.replace("fullscreen.ppm", "windowed.ppm"),
            complete.replace("/virtio/pointer", "/bochs/pointer"),
            complete.replace("{} 1", "There is no console to take a screendump from 0", 1),
            "\n".join(complete.splitlines()[:-2]) + "\n",
            complete + 'qmp_enter_screendump {"filename": "/old runner/virtio/closed.ppm"}\n',
        ):
            with self.subTest(data=data):
                self.set_lane("virtio", data)
                with self.assertRaises(ValueError):
                    evidence(self.root, SCENE, characterize=True)

    def test_mixed_image_or_changed_event_selection_fails(self):
        folder = self.root / "virtio"
        selection = folder / EVENTS_FILE
        selection.write_text("\n".join(EVENTS[:-1]) + "\n", encoding="ascii")
        with self.assertRaisesRegex(ValueError, "event selection"):
            evidence(self.root, SCENE)
        qemu_args(folder)
        (folder / "qemu.json").write_text(json.dumps({"image": {"sha256": "b" * 64}}), encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "image provenance"):
            evidence(self.root, SCENE)

    def test_bochs_gpu_event_is_fatal_but_prefix_is_supported(self):
        captures, _ = read_trace("\n".join("12@123.004567:" + line for line in trace("bochs").splitlines()), "bochs")
        self.assertEqual(tuple(captures), FRAMES)
        self.set_lane("bochs", trace("bochs", {"pointer": [CURSOR]}))
        with self.assertRaisesRegex(ValueError, "Bochs trace"):
            evidence(self.root, SCENE, characterize=True)

    def test_same_parser_supports_other_exact_capture_sequences(self):
        frames = ("full", "partial")
        captures, records = read_trace(trace("virtio", {"partial": [XFER, FLUSH]}, frames), "virtio", frames)
        self.assertEqual(tuple(captures), frames)
        self.assertEqual([event.resource for event in records], [0x2A, 0x2A])


if __name__ == "__main__":
    unittest.main()
