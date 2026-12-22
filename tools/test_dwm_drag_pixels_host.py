#!/usr/bin/env python3
"""Reject a drag false pass where identical target pixels never changed."""
from hashlib import sha256
from pathlib import Path
from unittest.mock import patch
import unittest

from dwm_cadence import DRAG_OFFSET_X, DRAG_PATCH, RESOLUTIONS, verify_drag


def pattern(box):
    left, top, right, bottom = box
    return bytes(
        channel
        for y in range(top, bottom)
        for x in range(left, right)
        for channel in (x - left, y - top, (x - left) + (y - top) + 32)
    )


def capture(resolution, *patches):
    width, height = resolution
    rgb = bytearray(bytes((18, 44, 59)) * (width * height))
    for box in patches:
        left, top, right, bottom = box
        pixels = pattern(box)
        span = (right - left) * 3
        for index, y in enumerate(range(top, bottom)):
            start = (y * width + left) * 3
            rgb[start:start + span] = pixels[index * span:(index + 1) * span]
    return f"P6\n{width} {height}\n255\n".encode() + rgb


class DragPixels(unittest.TestCase):
    def verify(self, resolution, initial, final):
        images = {"before-drag.ppm": capture(resolution, *initial),
                  "after-drag.ppm": capture(resolution, *final)}
        with patch.object(Path, "read_bytes", lambda file: images[file.name]):
            return verify_drag(Path("synthetic"), resolution)

    def test_exact_translated_patch_changes_both_regions(self):
        for resolution in RESOLUTIONS.values():
            with self.subTest(resolution=resolution):
                data = self.verify(resolution, [DRAG_PATCH], [self.destination(DRAG_OFFSET_X)])
                self.assertEqual(data["calculator_patch_sha256"], sha256(pattern(DRAG_PATCH)).hexdigest())

    def test_disappearing_source_with_unchanged_target_is_not_motion(self):
        target = self.destination(DRAG_OFFSET_X)
        with self.assertRaisesRegex(ValueError, "did not move"):
            self.verify(RESOLUTIONS["1920x1080"], [DRAG_PATCH, target], [target])

    def test_old_copy_and_wrong_offset_remain_invalid(self):
        for final in ([DRAG_PATCH, self.destination(DRAG_OFFSET_X)], [self.destination(DRAG_OFFSET_X - 1)]):
            with self.assertRaisesRegex(ValueError, "did not move"):
                self.verify(RESOLUTIONS["1920x1080"], [DRAG_PATCH], final)

    @staticmethod
    def destination(offset):
        left, top, right, bottom = DRAG_PATCH
        return left + offset, top, right + offset, bottom


if __name__ == "__main__":
    unittest.main()
