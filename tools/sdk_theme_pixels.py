"""Compare the real QEMU framebuffer's client rectangle to native CPU pixels."""
from pathlib import Path
import hashlib
import json
import re


def rgb_hash(data):
    value = 0xcbf29ce484222325
    for byte in data:
        value = ((value ^ byte) * 0x100000001b3) & ((1 << 64) - 1)
    return value


def find_canvas(data, width, height, cw, ch, color, digest):
    """Locate a full client RGB rectangle, considering only pixel-aligned rows."""
    if not (0 < cw <= width and 0 < ch <= height):
        return None
    row = color * cw
    stride = width * 3
    search_end = (height - ch + 1) * stride
    start = 0
    while (position := data.find(row, start, search_end)) >= 0:
        # Even a match starting inside the previous pixel must not skip the
        # next aligned pixel.
        remainder = position % 3
        start = position + 3 - remainder
        if remainder:
            continue
        y, x = divmod(position // 3, width)
        if x + cw > width:  # Reject a background match crossing a scanline.
            continue
        canvas = b"".join(data[position + r * stride:position + r * stride + cw * 3]
                          for r in range(ch))
        if rgb_hash(canvas) == digest:
            return x, y
    return None


def pixel_at(data, width, height, x, y, label):
    if not (0 <= x < width and 0 <= y < height):
        raise RuntimeError(f"{label}: pixel coordinate outside the framebuffer")
    offset = (y * width + x) * 3
    return data[offset:offset + 3]


def verify(root: Path, fixture="theme", serial_path: Path | None = None):
    marker, states = {
        "theme": ("SDKTHEME", ("dark", "light", "restored")),
        "effects": ("SDKEFFECTS", ("dark", "narrow", "light", "restored")),
        "backdrop": ("SDKBACKDROP", ("dark", "changed", "light", "restored")),
        "motion": ("SDKMOTION", ("idle", "active", "restored", "reduced")),
    }[fixture]
    labels = set(states)
    pattern = "|".join(states)
    serial = (serial_path or root / 'build/qemu-serial.full.log').read_text(errors='replace')
    expected = dict(re.findall(rf'\[{marker}\] ({pattern}) hash=([0-9a-f]{{16}})', serial))
    if set(expected) != labels:
        raise RuntimeError('Theme fixture did not report all native pixel hashes')
    golden = json.loads((root / f'tools/fixtures/sdk_{fixture}_golden.json').read_text())
    if golden['version'] != 1 or expected != golden['rgb_fnv1a64']:
        raise RuntimeError('Rendered defaults differ from the reviewed theme golden')
    if hashlib.sha256((root / 'assets/fonts/DejaVuSans.ttf').read_bytes()).hexdigest() != golden['font_sha256']:
        raise RuntimeError('Theme golden font changed; review the visual baseline')
    cw, ch = golden['width'], golden['height']
    for label, digest in expected.items():
        raw = (root / f'build/sdk-{fixture}-{label}.ppm').read_bytes()
        header = re.match(rb'P6\s+(\d+)\s+(\d+)\s+255\s', raw)
        if not header:
            raise RuntimeError('Unexpected QEMU screendump format')
        width, height = map(int, header.groups())
        data = raw[header.end():]
        if width <= 0 or height <= 0:
            raise RuntimeError('Invalid QEMU framebuffer dimensions')
        if len(data) != width * height * 3:
            raise RuntimeError('Truncated QEMU framebuffer capture')
        profile = 'light' if label == 'light' else 'dark'
        source = (root / f'assets/dwm/sdk/{profile}.dss').read_text()
        color = re.search(r'\$window-bg:\s*#([0-9a-f]{6});', source).group(1)
        matched = find_canvas(data, width, height, cw, ch, bytes.fromhex(color), int(digest, 16))
        if matched is None:
            raise RuntimeError(f'{label}: actual framebuffer differs from the native rendered canvas')
        if fixture == "theme":
            panel_color = re.search(r'\$surface:\s*#([0-9a-f]{6});', source).group(1)
            if pixel_at(data, width, height, width - 32, 14, 'shell panel') != bytes.fromhex(panel_color):
                raise RuntimeError(f'{label}: compositor panel does not match shared $surface')
            print(f'[{marker}] shell panel {label}: shared token pixels OK')
            # Window close chip moves with the same DSS rect used by hit testing.
            inset = 18 if label == 'light' else 6
            chip_x, chip_y = matched[0] + cw - inset - 7, matched[1] - 13
            chip_color = re.search(r'\$accent:\s*#([0-9a-f]{6});', source).group(1)
            if pixel_at(data, width, height, chip_x, chip_y, 'window control') != bytes.fromhex(chip_color):
                raise RuntimeError(f'{label}: window control does not follow shared DSS geometry')
            print(f'[{marker}] window control {label}: shared geometry pixels OK')
            # Fill in the packaged arrow at hotspot 0,0.
            cursor_fill = bytes.fromhex('ff00ff' if label == 'light' else 'ffffff')
            if pixel_at(data, width, height, 1, 3, 'software cursor') != cursor_fill:
                raise RuntimeError(f'{label}: software cursor does not match the selected DSS fill')
            print(f'[{marker}] cursor {label}: shared token pixels OK')
        print(f'[{marker}] framebuffer {label} {cw}x{ch} at {matched}: exact pixels OK')
