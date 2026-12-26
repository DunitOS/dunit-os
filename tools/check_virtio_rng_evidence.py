#!/usr/bin/env python3
"""Verify native legacy RNG evidence for the actual device-advertised ring."""
import argparse
import json
from pathlib import Path
import re
import unittest

READY = re.compile(r"\[VIRTIO-RNG\] ready queue_size=(\d+) queue_bytes=(\d+) seeded=(\d+)B")
BAD = ("[VIRTIO-RNG] init failed", "[VIRTIO-RNG] device offline", "[VIRTIO-RNG] unavailable", "[PANIC]", "[USER-FAULT]")


def verify(serial: str) -> tuple[int, int]:
    if any(marker in serial for marker in BAD) or "[TERM-007] Starting main loop" not in serial:
        raise ValueError("native RNG did not reach clean terminal readiness")
    lines = [line for line in serial.splitlines() if line.startswith("[VIRTIO-RNG] ready")]
    match = READY.fullmatch(lines[0]) if len(lines) == 1 else None
    if match is None:
        raise ValueError("expected exactly one native RNG readiness report")
    size, extent, seed = map(int, match.groups())
    if size < 1 or size > 1024 or size & (size - 1):
        raise ValueError("unsupported legacy queue size")
    # Independent split-ring wire layout: descriptors, avail header/entries,
    # 4 KiB used-ring alignment, used header/entries; existing 8-page cap.
    avail_end = 16 * size + 6 + 2 * size
    used = (avail_end + 4095) & ~4095
    expected = used + 6 + 8 * size
    if extent != expected or extent > 8 * 4096 or seed != 64:
        raise ValueError("native RNG extent or actual seed length differs")
    return size, extent


def report_serial(report_path: Path, serial_path: Path) -> str:
    report = json.loads(report_path.read_text())
    if (report.get("ok") is not True or report.get("booted") is not True
            or report.get("markers_checked") is not True or report.get("exit_code") != 0
            or report.get("missing_markers") != [] or report.get("forbidden_hits") != []
            or Path(report.get("full_serial_log", "")).resolve() != serial_path.resolve()):
        raise ValueError("native RNG harness did not verify this serial transcript")
    return serial_path.read_text()


class EvidenceTests(unittest.TestCase):
    def test_device_advertised_sizes(self):
        for size, extent in ((8, 4166), (1024, 28678)):
            self.assertEqual(verify(f"[VIRTIO-RNG] ready queue_size={size} queue_bytes={extent} seeded=64B\n[TERM-007] Starting main loop\n"), (size, extent))

    def test_reject_wrong_extent_seed_or_duplicate(self):
        good = "[VIRTIO-RNG] ready queue_size=8 queue_bytes=4166 seeded=64B\n[TERM-007] Starting main loop\n"
        for bad in (good.replace("4166", "4165"), good.replace("64B", "1B"), good.replace("size=8", "size=3"), good.replace("size=8", "size=2048"), good.replace("[TERM-007] Starting main loop", ""), good + good, good + "[VIRTIO-RNG] device offline"):
            with self.assertRaises(ValueError):
                verify(bad)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--self-test", action="store_true")
    parser.add_argument("--report", type=Path)
    parser.add_argument("--serial", type=Path)
    args = parser.parse_args()
    if args.self_test:
        unittest.main(argv=[__file__])
    else:
        if args.report is None or args.serial is None:
            parser.error("--report and --serial required")
        size, extent = verify(report_serial(args.report, args.serial))
        print(f"[RNG-EVIDENCE] actual queue_size={size}, exact split-ring bytes={extent}, seeded=64B PASS")


if __name__ == "__main__":
    main()
