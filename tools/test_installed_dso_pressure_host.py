#!/usr/bin/env python3
"""Verify strict record/provenance and independent System fixture allocation."""
import json
from pathlib import Path
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

from install_disk import SECTOR_SIZE, format_dunitfs
from test_installed_dso_pressure import (
    BIOS_RUNS, BIOS_WORKDIR, CASES, DSO_A, DSO_B, PAIR, PRESSURE, aggregate, boot_trial,
    firmware_arguments, firmware_proof, parse_sample, series_plan, series_workdir, verify_dso_nodes,
    write_measurements,
)

ELF, DSO = "c56d7f430fc22325", "d64130b5f1f22325"


def records(sample_id="r0042", case=CASES[0]):
    control, load, schedule = case
    begin = (PRESSURE, 400000000, 130000000) if load == "pressure" else (0, 400000000, 400000000)
    finish = (120000000, 389000000) if load == "pressure" else (390000000, 390000000)
    first_ns, pmm_first = (0, 0) if schedule == "pair" else (40000, 127000000)
    return [
        f"[DSO-P2] {sample_id} begin {control} {load} {schedule} {' '.join(map(str, begin))}",
        f"[DSO-P2] {sample_id} guest-cold 10 11 {ELF} {DSO} 61000 {first_ns} 60000 129000000 {pmm_first} 126975424 135000000",
        f"[DSO-P2] {sample_id} post-prime 12 13 {ELF} {DSO} 62000 {first_ns} 60000 129000000 {pmm_first} 126990000 135000000",
        f"[DSO-P2] {sample_id} done {' '.join(map(str, finish))}",
    ]


def sample(case=CASES[0], sample_id="r0042", lines=None):
    rows = lines if lines is not None else records(sample_id, case)
    return parse_sample("\n".join(rows) + "\n", sample_id, case, (ELF, DSO))


class PhaseRecords(unittest.TestCase):
    def test_exact_metrics_and_identical_mirror(self):
        rows = records()
        rows.insert(3, "[STDOUT] " + rows[2])
        result = sample(lines=rows)
        cold = result["phases"]["guest-cold"]
        self.assertEqual(cold["workers"], [10, 11])
        self.assertEqual(cold["pmm_marginal_first_bytes"], 2000000)
        self.assertEqual(cold["pmm_marginal_second_bytes"], 24576)
        self.assertEqual(result["pressure"]["bytes"], 0)

    def test_identity_order_checksum_and_two_live_witness_are_required(self):
        original = records()
        for bad in [original[:-1], [original[0], original[2], original[1], original[3]],
                    [*original, "[DSO-P2] r0042 extra wrong"],
                    [*original, original[2].replace("62000", "63000")],
                    [*original, original[2].replace("r0042", "r0000")],
                    [*original[:2], original[2].replace(DSO, ELF), original[3]],
                    [*original[:2], original[2].replace("12 13", "10 11"), original[3]]]:
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                sample(lines=bad)
        with self.assertRaisesRegex(ValueError, "condition mismatch"):
            sample(CASES[1], lines=original)

    def test_fixed_pressure_requires_residency_and_reclaim_evidence(self):
        case = ("same", "pressure", "serial")
        rows = records(case=case)
        self.assertEqual(sample(case)["pressure"]["bytes"], PRESSURE)
        for index, old, new in ((0, str(PRESSURE), str(PRESSURE - 4096)),
                                (0, "130000000", "132000000"),
                                (3, "389000000", "130000000")):
            bad = rows.copy()
            bad[index] = bad[index].replace(old, new)
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                sample(case, lines=bad)

    def test_pair_does_not_attribute_memory_or_time_to_worker_one(self):
        self.assertIsNone(sample(PAIR)["phases"]["guest-cold"]["first_dso_ready_ns"])
        bad = records(case=PAIR)
        bad[1] = bad[1].replace("61000 0", "61000 1000")
        with self.assertRaisesRegex(ValueError, "per-worker metrics"):
            sample(PAIR, lines=bad)

    def test_repeated_boot_counts_and_exact_treatments(self):
        rows = [sample(case, f"r{5 * index + attempt:04d}")
                for index, case in enumerate(CASES) for attempt in range(5)]
        stats = aggregate(rows, CASES, 5)
        self.assertEqual(stats["same-idle-serial"]["guest-cold"]["both_dso_ready_ns"]["mad"], 0)
        with self.assertRaises(ValueError):
            aggregate(rows[:-1], CASES, 5)
        with self.assertRaises(ValueError):
            aggregate(rows[:4], CASES, 1)
        with self.assertRaises(ValueError):
            aggregate([*rows[:-1], rows[0]], CASES, 5)
        for row in rows:
            row["identity"] = {"dispatch_cpus": 4}
        self.assertIn("same-idle-serial", aggregate(rows, CASES, 5))
        rows[-1]["identity"] = {"dispatch_cpus": 1}
        with self.assertRaisesRegex(ValueError, "mixed firmware, image"):
            aggregate(rows, CASES, 5)

    def test_exact_partition_digests_are_exported_as_hex_not_raw_bytes(self):
        with tempfile.TemporaryDirectory() as folder:
            out = Path(folder) / "measurements.json"
            write_measurements(out, {"rows": [sample()]}, bytes([0xab]) * 32, bytes([0xcd]) * 32)
            decoded = json.loads(out.read_text(encoding="utf-8"))
            self.assertEqual(decoded["system_sha256"], "ab" * 32)
            self.assertEqual(decoded["esp_sha256"], "cd" * 32)
            self.assertEqual(decoded["rows"][0]["id"], "r0042")


class FirmwareSelection(unittest.TestCase):
    base_command = ["qemu-system-x86_64", "-machine", "q35,accel=kvm",
                    "-drive", "file=trial.img,format=raw,if=ide"]
    ovmf_command = base_command + ["-drive", "if=pflash,format=raw,unit=0,readonly=on,file=/lib/OVMF_CODE.fd",
                                   "-drive", "if=pflash,format=raw,unit=1,file=/trial/ovmf-vars.fd"]

    def test_supplement_fixes_all_25_attempts_without_changing_uefi_default(self):
        repeats, cases = series_plan("bios", "kvm", BIOS_RUNS, False, False)
        self.assertEqual((repeats, cases), (5, CASES + (PAIR,)))
        self.assertEqual(repeats * len(cases), 25)
        self.assertEqual(series_plan("uefi", "tcg", 5, False, False), (5, CASES))
        self.assertEqual(series_plan("uefi", "tcg", 5, True, True), (1, CASES + (PAIR,)))
        self.assertEqual(firmware_arguments("uefi"), ["--uefi"])
        self.assertEqual(firmware_arguments("bios"), [])
        for accel, count, functional in (("tcg", 5, False), ("kvm", 6, False), ("kvm", 5, True)):
            with self.subTest(accel=accel, count=count, functional=functional), self.assertRaises(ValueError):
                series_plan("bios", accel, count, functional, True)

    def test_bios_reports_cannot_be_placed_in_uefi_directory(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder).resolve()
            self.assertEqual(series_workdir(root, "uefi"), root)
            self.assertEqual(series_workdir(root, "bios"), root / BIOS_WORKDIR)
            with self.assertRaisesRegex(ValueError, "reserved BIOS lane"):
                series_workdir(root / BIOS_WORKDIR / "arbitrary", "uefi")
            (root / BIOS_WORKDIR).symlink_to(root, target_is_directory=True)
            with self.assertRaisesRegex(ValueError, "symlink"):
                series_workdir(root, "bios")

    def test_bios_requires_exact_hal_witness_and_default_argument_proof(self):
        bios = "[BOOT] START\r\n[BOOT] firmware=BIOS\r\n"
        uefi = "[BOOT] firmware=UEFI\n"
        self.assertEqual(firmware_proof("bios", bios, self.base_command),
                         {"selector": "bios", "boot_marker": "[BOOT] firmware=BIOS",
                          "firmware_source": "QEMU default BIOS"})
        self.assertEqual(firmware_proof("uefi", uefi, self.ovmf_command)["selector"], "uefi")
        for serial in ("", uefi, bios + uefi, bios * 2, bios.strip() + " extra",
                       "[STDOUT] [BOOT] firmware=BIOS\n"):
            with self.subTest(serial=serial), self.assertRaisesRegex(ValueError, "exact"):
                firmware_proof("bios", serial, self.base_command)
        with self.assertRaisesRegex(ValueError, "without pflash"):
            firmware_proof("bios", bios, self.ovmf_command)
        with self.assertRaisesRegex(ValueError, "fresh VARS"):
            firmware_proof("uefi", uefi, self.base_command)
        with self.assertRaisesRegex(ValueError, "explicit QEMU BIOS"):
            firmware_proof("bios", bios, self.base_command + ["-bios", "override.bin"])

    def test_aggregate_rejects_mixed_and_mislabeled_firmware(self):
        markers = {"bios": "[BOOT] firmware=BIOS\n", "uefi": "[BOOT] firmware=UEFI\n"}
        proof = {lane: {"firmware": firmware_proof(lane, marker, command)}
                 for (lane, marker), command in zip(markers.items(), (self.base_command, self.ovmf_command))}
        rows = [dict(sample(CASES[0], f"r{i:04d}"), identity=proof["bios"]) for i in range(5)]
        self.assertIn("same-idle-serial", aggregate(rows, CASES[:1], 5, firmware="bios"))
        with self.assertRaisesRegex(ValueError, "selected firmware"):
            aggregate(rows, CASES[:1], 5, firmware="uefi")
        rows[-1]["identity"] = proof["uefi"]
        with self.assertRaisesRegex(ValueError, "mixed firmware"):
            aggregate(rows, CASES[:1], 5, firmware="bios")

    def test_trial_does_not_retry_with_another_firmware_on_failure(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            failed = SimpleNamespace(returncode=1, stdout="{}", stderr="boot timeout")
            with patch("test_installed_dso_pressure.subprocess.run", return_value=failed) as launch:
                with self.assertRaisesRegex(ValueError, "guest failed"):
                    boot_trial(root / "failed", root / "trial.img", "bios", "kvm",
                               "r0000", CASES[0], (ELF, DSO))
            launch.assert_called_once()
            argv = launch.call_args.args[0]
            self.assertNotIn("--uefi", argv)
            self.assertEqual(argv[argv.index("--accel") + 1], "kvm")
            marker = json.loads((root / "failed" / "markers.json").read_text())
            self.assertIn("[BOOT] firmware=BIOS", marker["required"])


class DistinctDsoNodes(unittest.TestCase):
    def test_regular_identical_payloads_have_distinct_extents(self):
        with tempfile.TemporaryDirectory() as folder:
            image = Path(folder) / "dso-fixture.img"
            start, blocks = 20, 1024
            dso = bytes(range(255)) * 13
            with image.open("xb") as file:
                file.truncate((start + blocks) * SECTOR_SIZE)
            for different in (False, True):
                files = {DSO_A: dso, DSO_B: dso + (b"x" if different else b"")}
                format_dunitfs(image, start, blocks, files)
                if different:
                    with self.assertRaises(ValueError):
                        verify_dso_nodes(image, (start, blocks), dso)
                else:
                    entries = verify_dso_nodes(image, (start, blocks), dso)
                    self.assertEqual(len({entry["node"] for entry in entries}), 2)
                    self.assertEqual(len({entry["first_sector"] for entry in entries}), 2)
            format_dunitfs(image, start, blocks, {DSO_A: dso})
            with self.assertRaisesRegex(ValueError, "missing duplicate DSO node"):
                verify_dso_nodes(image, (start, blocks), dso)


if __name__ == "__main__":
    unittest.main()
