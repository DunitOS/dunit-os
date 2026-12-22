#!/usr/bin/env python3
"""Exercise the C disk-pressure evidence reader with source-derived host records."""

import json
from pathlib import Path
import re
import sys
import tempfile
import unittest
from unittest.mock import patch

import test_installed_disk_pressure as runner


MARK = "[DISK-PRESSURE] "
MIB = 1024 * 1024
PATHS = ("/persist/disk-pressure/musl_disk_pressure_worker",
         "/persist/disk-pressure/libdunit_disk_pressure.so")
FNV_FILE = ("8888888888888888", "aaaaaaaaaaaaaaaa")


def files(verb):
    return [f"{MARK}{verb} {path} bytes={2 * MIB + size} fnv1a64={digest}"
            for path, digest, size in zip(PATHS, FNV_FILE, (512, 4096), strict=True)]


def serial(mode):
    rows = files("verified")
    if mode == "pressure":
        rows += [f"{MARK}anonymous_bytes={264 * MIB} free_before={328 * MIB} free_loaded={63 * MIB}"]
    rows += ["[USER-RSS] pid=41 owned=520 borrowed=514 inaccessible=0 page_tables=4 pmm_free_bytes=65011712",
             "[USER-RSS] pid=42 owned=521 borrowed=516 inaccessible=3 page_tables=5 pmm_free_bytes=62914560",
             f"{MARK}{mode} overlap first_pid=41 second_pid=42 elf=c56d7f430fc22325 dso=d64130b5f1f22325 ready_ns=53000000",
             f"{MARK}{mode} dso pmm_free_before={56 * MIB} first={54 * MIB} both={54 * MIB - 8192}",
             f"{MARK}{mode} reaped pmm_free_bytes={59 * MIB}"]
    if mode == "pressure":
        rows += [f"{MARK}anonymous pressure reclaimed free_before_unmap={60 * MIB} free_after_unmap={325 * MIB}"]
    return "\r\n".join("[STDOUT] " + row if row.startswith(MARK) else row for row in rows) + "\r\n"


class PressureEvidence(unittest.TestCase):
    def setUp(self):
        self.seed = runner.fingerprints("\n".join(files("saved")), "saved")

    def test_hashes_come_from_both_complete_fixture_patterns(self):
        header = (runner.ROOT / "userspace/ctests/disk_pressure_fixture.h").read_text()
        halves = [int(value, 16) for value in re.findall(
            r"DISK_PRESSURE_(?:ELF|DSO)_(?:FIRST|LAST)_BYTE = (0x[0-9a-f]+)", header)]
        self.assertEqual(len(halves), 4)
        hashes = []
        for left, right in zip(halves[::2], halves[1::2], strict=True):
            value = 14695981039346656037
            for byte in (left, right):
                for _ in range(MIB):
                    value = ((value ^ byte) * 1099511628211) & ((1 << 64) - 1)
            hashes.append(f"{value:016x}")
        self.assertEqual(tuple(hashes), runner.PAYLOAD_HASHES)

    def test_valid_existing_modes_and_adjacent_identical_echo(self):
        for mode in ("verify", "pressure"):
            with self.subTest(mode=mode):
                log = serial(mode)
                base = runner.measurements(log, mode, self.seed)
                rows = log.splitlines()
                rows.insert(1, rows[0])
                self.assertEqual(runner.measurements("\n".join(rows), mode, self.seed), base)
                self.assertEqual(base["workers"][0]["rss_bytes_at_barrier"], (520 + 514) * 4096)
                self.assertEqual(base["pair_ready_ns"], 53_000_000)
                if mode == "pressure":
                    self.assertEqual(base["anonymous_bytes"], 264 * MIB)
                else:
                    self.assertNotIn("anonymous_bytes", base)

    def test_rejects_bad_seed_paths_sizes_digests_and_duplicate_rows(self):
        first, second = files("saved")
        for rows in ([second, first], [first, first], [first, second.replace(PATHS[1], PATHS[0])],
                     [first, second, first], [first, first.replace(FNV_FILE[0], "0" * 16), second],
                     [first, second.replace(str(2 * MIB + 4096), str(2 * MIB - 1))],
                     [first, second + " trailing"], [first, second.replace(FNV_FILE[1], "1" * 15)],
                     [first, second.replace(str(2 * MIB + 4096), str(1 << 64))]):
            with self.subTest(rows=rows), self.assertRaises(ValueError):
                runner.fingerprints("\n".join(rows), "saved")
        with self.assertRaisesRegex(ValueError, "fingerprints differ"):
            runner.measurements(serial("verify").replace(FNV_FILE[0], "0" * 16), "verify", self.seed)

    def test_rejects_duplicate_out_of_order_or_mismatched_phase(self):
        log = serial("pressure")
        rows = log.splitlines()
        for bad in (rows[:6] + [rows[5].replace("53000000", "63000000")] + rows[6:],
                    rows[:6] + [rows[7], rows[6], rows[8]],
                    rows[:6] + [rows[6].replace("pressure dso", "verify dso")] + rows[7:]):
            with self.subTest(rows=bad), self.assertRaises(ValueError):
                runner.measurements("\n".join(bad), "pressure", self.seed)

    def test_rejects_bad_hashes_pid_timing_and_missing_residency(self):
        good = serial("verify")
        bads = [(good.replace("c56d7f430fc22325", "0" * 16), "checksum"),
                (good.replace("d64130b5f1f22325", "0" * 16), "checksum"),
                (good.replace("ready_ns=53000000", "ready_ns=0"), "timing"),
                (good.replace("second_pid=42", "second_pid=41"), "distinct"),
                (good.replace("second_pid=42", "second_pid=0"), "distinct"),
                (good.replace("owned=520", "owned=511"), "residency"),
                (good.replace("borrowed=516", "borrowed=511"), "residency")]
        rows = good.splitlines()
        bads.extend(("\n".join(bad), hint) for bad, hint in (
            (rows[:3] + [rows[2]] + rows[3:], "duplicate RSS"),
            (rows[:3] + rows[4:] + [rows[3]], "before the overlap"),
        ))
        for bad, hint in bads:
            with self.subTest(hint=hint), self.assertRaisesRegex(ValueError, hint):
                runner.measurements(bad, "verify", self.seed)

    def test_rejects_backend_reclaim_and_pressure_false_passes(self):
        good = serial("pressure")
        for old, new, hint in (
                (f"before={56 * MIB}", f"before={56 * MIB - 1}", "sharing"),
                (f"both={54 * MIB - 8192}", f"both={53 * MIB}", "sharing"),
                (f"reaped pmm_free_bytes={59 * MIB}", f"reaped pmm_free_bytes={58 * MIB - 8193}", "reclaimed"),
                (f"anonymous_bytes={264 * MIB}", f"anonymous_bytes={263 * MIB}", "residency"),
                (f"free_loaded={63 * MIB}", f"free_loaded={64 * MIB + 1}", "residency"),
                (f"free_after_unmap={325 * MIB}", f"free_after_unmap={324 * MIB - 1}", "fully reclaimed")):
            self.assertIn(old, good)
            with self.subTest(old=old), self.assertRaisesRegex(ValueError, hint):
                runner.measurements(good.replace(old, new), "pressure", self.seed)

    def test_cli_retains_report_shape_and_three_original_guest_phases(self):
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp)
            (path / "build").mkdir()
            (path / "build/initrd.img").write_bytes(b"initrd mock")
            observed = []

            def fake_phase(workdir, contract, boot, firmware):
                observed.append((workdir.name, contract, boot[0], firmware))
                workdir.mkdir()
                if workdir.name == "seed":
                    (workdir / "dunit-test-disk.img").write_bytes(b"disposable mock")
                    content = "\n".join(files("saved"))
                else:
                    self.assertTrue(Path(boot[1]).is_file())
                    self.assertEqual(boot[2], "--uefi")
                    content = serial(workdir.name)
                (workdir / "qemu-serial.full.log").write_text(content)
                return 0

            with patch.object(runner, "ROOT", path), patch.object(runner, "run_phase", fake_phase), \
                    patch.object(sys, "argv", ["runner", "--workdir", str(path / "out")]):
                self.assertEqual(runner.main(), 0)
            self.assertEqual(observed, [
                ("seed", "m6_disk_pressure_seed_markers.json", "--build-disk", "BIOS"),
                ("verify", "m6_disk_pressure_verify_markers.json", "--disk", "UEFI"),
                ("pressure", "m6_disk_pressure_markers.json", "--disk", "UEFI"),
            ])
            (report,) = (path / "out").glob("run-*/measurements.json")
            contents = json.loads(report.read_text())
            self.assertEqual(contents, {"boot_archive_bytes": len(b"initrd mock"), "files": self.seed,
                                       "modes": {mode: runner.measurements(serial(mode), mode, self.seed)
                                                 for mode in ("verify", "pressure")}})
            self.assertFalse((report.parent / "seed/dunit-test-disk.img").exists())


if __name__ == "__main__":
    unittest.main()
