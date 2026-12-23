#!/usr/bin/env python3
"""Synthetic host RGB geometry checks; no native renderer or VM is launched."""
import contextlib
import hashlib
from io import StringIO
import json
from pathlib import Path
import tempfile
import unittest

import sdk_theme_pixels as oracle


FIXTURES = {
    "theme": ("SDKTHEME", ("dark", "light", "restored")),
    "effects": ("SDKEFFECTS", ("dark", "narrow", "light", "restored")),
    "backdrop": ("SDKBACKDROP", ("dark", "changed", "light", "restored")),
    "motion": ("SDKMOTION", ("idle", "active", "restored", "reduced")),
}
COLORS = {
    "dark": ("121820", "1c2630", "62b5e5"),
    "light": ("f4f6fa", "ffffff", "005fa8"),
}
WIDTH, HEIGHT = 120, 70
CW, CH = 36, 24
X = 30


def pixel(data, width, x, y, color):
    start = (y * width + x) * 3
    data[start:start + 3] = bytes.fromhex(color)


def put_canvas(data, width, x, y, cw, ch, pixels):
    for row in range(ch):
        start = ((y + row) * width + x) * 3
        data[start:start + cw * 3] = pixels[row * cw * 3:(row + 1) * cw * 3]


def canvas(cw, ch, background, marker=0):
    # A full background-colored first row is the fixture's search anchor.
    return bytes.fromhex(background) * cw + bytes(
        value
        for y in range(1, ch)
        for x in range(cw)
        for value in (x % 97, y % 83, (x + y + marker) % 191)
    )


def fnv(data):
    value = 14695981039346656037
    for byte in data:
        value ^= byte
        value = value * 1099511628211 % (1 << 64)
    return value


def baseline_find_canvas(data, width, height, cw, ch, color, digest):
    """Previous fixed-scene search, retained only for differential host checks."""
    row = color * cw
    start = 0
    while (position := data.find(row, start)) >= 0:
        start = position + 3
        if position % 3:
            continue
        x, y = (position // 3) % width, (position // 3) // width
        if x + cw > width or y + ch > height:
            continue
        image = b"".join(data[((y + r) * width + x) * 3:
                              ((y + r) * width + x + cw) * 3] for r in range(ch))
        if oracle.rgb_hash(image) == digest:
            return x, y
    return None


class ThemePixels(unittest.TestCase):
    def make_fixture(self, directory, fixture, y, *, grayscale=False):
        root = Path(directory)
        colors = {profile: (("888888", *values[1:]) if grayscale else values)
                  for profile, values in COLORS.items()}
        for name in ("assets/fonts", "assets/dwm/sdk", "tools/fixtures", "build"):
            (root / name).mkdir(parents=True, exist_ok=True)
        font = b"synthetic host-only font identity"
        (root / "assets/fonts/DejaVuSans.ttf").write_bytes(font)
        for profile, (background, surface, accent) in colors.items():
            (root / f"assets/dwm/sdk/{profile}.dss").write_text(
                f"$window-bg: #{background};\n$surface: #{surface};\n$accent: #{accent};\n")
        marker, states = FIXTURES[fixture]
        hashes = {}
        for index, label in enumerate(states):
            profile = "light" if label == "light" else "dark"
            background, surface, accent = colors[profile]
            content = canvas(CW, CH, background, index)
            hashes[label] = f"{fnv(content):016x}"
            data = bytearray(bytes.fromhex("0a2040") * (WIDTH * HEIGHT))
            if grayscale:
                # The last two bytes of the immediately previous pixel are
                # identical to the gray anchor. The first byte-aligned match
                # can begin two bytes before the actual RGB pixel boundary.
                pixel(data, WIDTH, X - 1, y, "078888")
            put_canvas(data, WIDTH, X, y, CW, CH, content)
            if fixture == "theme":
                pixel(data, WIDTH, WIDTH - 32, 14, surface)
                pixel(data, WIDTH, 1, 3, "ff00ff" if profile == "light" else "ffffff")
                chip_x = X + CW - (18 if profile == "light" else 6) - 7
                # This is deliberately the historical wraparound location
                # when the actual title-bar chip would lie above the image.
                pixel(data, WIDTH, chip_x, (y - 13) % HEIGHT, accent)
            (root / f"build/sdk-{fixture}-{label}.ppm").write_bytes(
                f"P6\n{WIDTH} {HEIGHT}\n255\n".encode() + data)
        golden = {"version": 1, "width": CW, "height": CH,
                  "font_sha256": hashlib.sha256(font).hexdigest(),
                  "rgb_fnv1a64": hashes}
        (root / f"tools/fixtures/sdk_{fixture}_golden.json").write_text(json.dumps(golden))
        (root / "build/qemu-serial.full.log").write_text(
            "".join(f"[STDOUT] [{marker}] {label} hash={hashes[label]}\n" for label in states))
        return root

    def test_existing_four_fixture_shapes_keep_exact_client_pixels(self):
        for fixture in FIXTURES:
            with self.subTest(fixture=fixture), tempfile.TemporaryDirectory() as directory:
                root = self.make_fixture(directory, fixture, 26)
                with contextlib.redirect_stdout(StringIO()) as output:
                    oracle.verify(root, fixture)
                self.assertIn(f"at ({X}, 26): exact pixels OK", output.getvalue())

    def test_grayscale_row_anchor_finds_the_aligned_canvas(self):
        with tempfile.TemporaryDirectory() as directory:
            root = self.make_fixture(directory, "effects", 26, grayscale=True)
            with contextlib.redirect_stdout(StringIO()) as output:
                oracle.verify(root, "effects")
            self.assertIn(f"at ({X}, 26): exact pixels OK", output.getvalue())

    def test_offscreen_title_chip_does_not_wrap_to_last_scanlines(self):
        with tempfile.TemporaryDirectory() as directory:
            root = self.make_fixture(directory, "theme", 5)
            with contextlib.redirect_stdout(StringIO()):
                with self.assertRaisesRegex(RuntimeError, "window control.*outside"):
                    oracle.verify(root, "theme")


    def test_exact_rectangles_at_all_edges_match_previous_search_and_full_rgb_bytes(self):
        width, height, cw, ch = 19, 13, 5, 4
        for color in ("121820", "f4f6fa"):
            for x, y in ((0, 0), (0, height - ch), (width - cw, 0),
                         (width - cw, height - ch), (6, 5)):
                with self.subTest(color=color, x=x, y=y):
                    content = canvas(cw, ch, color)
                    data = bytearray(bytes.fromhex("0a2040") * (width * height))
                    put_canvas(data, width, x, y, cw, ch, content)
                    # Compare the complete RGB bytes, not just their marker hash.
                    cropped = bytes(data[((y + row) * width + x + col) * 3 + channel]
                                    for row in range(ch) for col in range(cw) for channel in range(3))
                    self.assertEqual(cropped, content)
                    args = (bytes(data), width, height, cw, ch, bytes.fromhex(color), fnv(content))
                    self.assertEqual(baseline_find_canvas(*args), (x, y))
                    self.assertEqual(oracle.find_canvas(*args), (x, y))
                    data[((y + ch - 1) * width + x + cw - 1) * 3] ^= 0x80
                    self.assertIsNone(oracle.find_canvas(bytes(data), *args[1:]))

    def test_seam_spanning_background_is_not_a_valid_row(self):
        width, height = 7, 5
        color = bytes.fromhex("121820")
        data = bytearray(bytes.fromhex("0a2040") * (width * height))
        data[(width - 2) * 3:(width + 2) * 3] = color * 4
        args = (bytes(data), width, height, 4, 1, color, fnv(color * 4))
        self.assertIsNone(baseline_find_canvas(*args))
        self.assertIsNone(oracle.find_canvas(*args))
        self.assertIsNone(oracle.find_canvas(bytes(data), width, height, width + 1, 1, color, 0))

    def test_pixel_coordinates_cannot_wrap_across_rows_or_image_edges(self):
        data = bytes(range(36))
        self.assertEqual(oracle.pixel_at(data, 4, 3, 0, 0, "pixel"), data[:3])
        self.assertEqual(oracle.pixel_at(data, 4, 3, 3, 2, "pixel"), data[-3:])
        for x, y in ((-1, 1), (4, 1), (2, -1), (2, 3)):
            with self.subTest(x=x, y=y), self.assertRaisesRegex(RuntimeError, "outside"):
                oracle.pixel_at(data, 4, 3, x, y, "pixel")

    def test_zero_dimension_ppm_is_not_a_capture(self):
        with tempfile.TemporaryDirectory() as directory:
            root = self.make_fixture(directory, "effects", 26)
            (root / "build/sdk-effects-dark.ppm").write_bytes(b"P6\n0 0\n255\n")
            with contextlib.redirect_stdout(StringIO()):
                with self.assertRaisesRegex(RuntimeError, "Invalid QEMU framebuffer dimensions"):
                    oracle.verify(root, "effects")


if __name__ == "__main__":
    unittest.main()
