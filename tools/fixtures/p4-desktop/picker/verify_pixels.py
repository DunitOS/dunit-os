#!/usr/bin/env python3
"""Check exact GUI canvas bytes inside QEMU captures (stock dark theme)."""
from pathlib import Path
import hashlib
import re
import sys

CW, CH = 640, 500


def locate(capture, expected):
    start = re.match(rb'P6\s+(\d+)\s+(\d+)\s+255\s', capture)
    if start is None:
        raise ValueError('not a QEMU 24-bit P6 screenshot')
    width, height = map(int, start.groups())
    data = capture[start.end():]
    if len(data) != width * height * 3 or len(expected) != CW * CH * 3:
        raise ValueError('invalid screenshot or canvas dimensions')
    # Use a nonuniform full middle row as the search anchor. Then compare
    # every byte of all 500 canvas rows; do not allow cropped/fuzzy matches.
    row = CH // 2
    anchor = expected[row * CW * 3:(row + 1) * CW * 3]
    matches = []
    offset = 0
    while (at := data.find(anchor, offset)) >= 0:
        offset = at + 1
        if at % 3:
            continue
        y, x = divmod(at // 3, width)
        top = y - row
        if top < 0 or top + CH > height or x + CW > width:
            continue
        if all(data[((top + i) * width + x) * 3:((top + i) * width + x + CW) * 3]
               == expected[i * CW * 3:(i + 1) * CW * 3] for i in range(CH)):
            matches.append((x, top))
    if len(matches) != 1:
        raise ValueError(f'expected exactly one exact canvas, found {len(matches)}')
    return matches[0]


def main(ref_root, ppm_root):
    for state in ('initial', 'confirm'):
        base = f'p4-cpp-picker-{state}'
        expected = (ref_root / f'{base}.rgb').read_bytes()
        capture = (ppm_root / f'{base}.ppm').read_bytes()
        print(f'{state}: exact {CW}x{CH} at {locate(capture, expected)}, '
              f'PPM SHA256 {hashlib.sha256(capture).hexdigest()}')


if __name__ == '__main__':
    if len(sys.argv) != 3:
        raise SystemExit(f'usage: {sys.argv[0]} RGB_REFERENCE_DIR SCREENSHOT_DIR')
    main(Path(sys.argv[1]), Path(sys.argv[2]))
