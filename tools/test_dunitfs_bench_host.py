#!/usr/bin/env python3
"""Check OP8 timing samples and scratch-disk QMP accounting without booting QEMU."""

import json
from pathlib import Path
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import dunitfs_bench as bench


def block_snapshot(device, **counters):
    return {
        "device": device, "node-name": f"{device}-raw", "qdev": f"{device}-frontend",
        "stats": dict.fromkeys(bench.BLOCK_STATS_FIELDS, 0) | counters,
        # A backing layer may count the very same operations. Do not sum it.
        "parent": {"stats": {"wr_operations": 100, "flush_total_time_ns": 1_000_000}},
    }


def block_report(device, **after):
    return {
        "before_commands": [block_snapshot(device, rd_operations=3, rd_bytes=1536),
                            block_snapshot("unrelated-disk")],
        "after_commands": [block_snapshot("unrelated-disk", wr_operations=999),
                           block_snapshot(device, rd_operations=9, rd_bytes=4608, **after)],
    }


def sequential_serial(mode, counts):
    return "\n".join(
        f"[DUNITFS-BENCH] mode={mode} chunk={chunk} trial={trial} bytes={bench.FILE_BYTES} "
        f"calls={bench.FILE_BYTES // chunk} ns={200 + trial if trial else 1_000_000} "
        f"fsync_ns={100 + trial if mode == 'write' else 0}"
        for chunk, count in zip(bench.CHUNKS, counts, strict=True)
        for trial in range(count)
    )


class TimingSamples(unittest.TestCase):
    def test_six_trials_per_chunk_and_warmup_excluded(self):
        samples = bench.samples(sequential_serial("write", (6, 6)), "write")
        for chunk in bench.CHUNKS:
            self.assertEqual(len(samples[chunk]["trials"]), 6)
            self.assertEqual(samples[chunk]["median_ns"], 203)
            self.assertEqual(samples[chunk]["median_fsync_ns"], 103)

    def test_rejects_unbalanced_trials_even_with_correct_total(self):
        for counts in ((7, 5), (5, 7), (12, 0)):
            with self.subTest(counts=counts), self.assertRaisesRegex(ValueError, "per chunk size"):
                bench.samples(sequential_serial("read", counts), "read")


class ReadaheadSamples(unittest.TestCase):
    @staticmethod
    def alternated_records():
        records = []
        for trial in range(bench.TRIALS):
            modes = ("serial", "interleaved")
            for mode in modes if trial % 2 == 0 else modes[::-1]:
                elapsed = 1_000_000 if trial == 0 else trial + (200 if mode == "serial" else 300)
                records.append(
                    f"[DUNITFS-READAHEAD] mode={mode} trial={trial} bytes=524288 calls=1024 ns={elapsed}"
                )
        return records

    def test_alternates_and_excludes_warmup_for_each_mode(self):
        scenes = bench.readahead_samples("\r\n".join(self.alternated_records()))
        for mode, expected_median in (("serial", 203), ("interleaved", 303)):
            self.assertEqual(len(scenes[mode]["trials"]), 6)
            self.assertEqual(scenes[mode]["trials"][0]["ns"], 1_000_000)
            self.assertEqual(scenes[mode]["median_ns"], expected_median)

    def test_rejects_reordering_with_all_per_mode_trials_intact(self):
        records = self.alternated_records()
        grouped = [row for mode in ("serial", "interleaved") for row in records if f"mode={mode} " in row]
        odd_trial_reversed = records[:2] + records[2:4][::-1] + records[4:]
        for bad in (grouped, odd_trial_reversed):
            with self.subTest(rows=bad[:4]), self.assertRaisesRegex(ValueError, "read-ahead order"):
                bench.readahead_samples("\n".join(bad))

    def test_rejects_incomplete_or_changed_work(self):
        records = self.alternated_records()
        with self.assertRaisesRegex(ValueError, "complete read-ahead timing records"):
            bench.readahead_samples("\n".join(records[:-1]))
        for before, after in (("bytes=524288", "bytes=524287"), ("calls=1024", "calls=1025"),
                              ("ns=1000000", "ns=0")):
            with self.subTest(after=after), self.assertRaisesRegex(ValueError, "unexpected read-ahead record"):
                bench.readahead_samples("\n".join([records[0].replace(before, after), *records[1:]]))


class BlockAccounting(unittest.TestCase):
    def test_accounts_only_the_requested_backend_and_excludes_boot(self):
        for bus, device in (("ahci", "ide0-hd0"), ("virtio", "dunitscratch")):
            with self.subTest(bus=bus), tempfile.TemporaryDirectory() as temporary:
                folder = Path(temporary)
                report = block_report(device, wr_operations=20, flush_operations=7,
                                      wr_total_time_ns=25, flush_total_time_ns=100)
                raw = folder / bench.BLOCK_STATS_FILE
                raw.write_text(json.dumps(report), encoding="utf-8")
                original = raw.read_bytes()
                summary = bench.phase_block_stats(folder, bus)
                self.assertEqual(summary["device"], device)
                self.assertEqual(summary["snapshots"], raw.name)
                self.assertEqual(summary["delta"]["rd_operations"], 6)
                self.assertEqual(summary["delta"]["rd_bytes"], 3072)
                self.assertEqual(summary["delta"]["wr_operations"], 20)
                self.assertEqual(summary["delta"]["flush_operations"], 7)
                self.assertEqual(summary["delta"]["wr_total_time_ns"], 25)
                self.assertEqual(summary["delta"]["flush_total_time_ns"], 100)
                self.assertEqual(raw.read_bytes(), original)

    def test_refuses_missing_or_ambiguous_device(self):
        report = block_report("dunitscratch")
        with self.assertRaisesRegex(ValueError, "expected one QMP backend"):
            bench.block_stats_delta(report, "ide0-hd0")
        report["after_commands"].append(block_snapshot("dunitscratch"))
        with self.assertRaisesRegex(ValueError, "expected one QMP backend"):
            bench.block_stats_delta(report, "dunitscratch")

    def test_refuses_counter_reset_and_backend_remapping(self):
        device = "ide0-hd0"
        report = block_report(device)
        report["after_commands"][-1]["stats"]["rd_operations"] = 2
        with self.assertRaisesRegex(ValueError, "went backwards"):
            bench.block_stats_delta(report, device)
        report["after_commands"][-1]["qdev"] = "different-frontend"
        with self.assertRaisesRegex(ValueError, "changed identity"):
            bench.block_stats_delta(report, device)

    def test_invalid_or_missing_counter_is_not_silently_zero(self):
        device = "dunitscratch"
        for value in (True, "4", -1, None):
            with self.subTest(value=value), self.assertRaisesRegex(ValueError, "invalid QMP counter"):
                report = block_report(device, flush_total_time_ns=value)
                bench.block_stats_delta(report, device)
        report = block_report(device)
        del report["after_commands"][-1]["stats"]["failed_flush_operations"]
        with self.assertRaisesRegex(ValueError, "invalid QMP counter"):
            bench.block_stats_delta(report, device)

    def test_failed_or_invalid_operations_are_retained(self):
        device = "dunitscratch"
        report = block_report(device, failed_flush_operations=1, invalid_wr_operations=2)
        delta = bench.block_stats_delta(report, device)["delta"]
        self.assertEqual(delta["failed_flush_operations"], 1)
        self.assertEqual(delta["invalid_wr_operations"], 2)

    def test_qemu_harness_collects_only_opt_in_workload_boots(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            args = SimpleNamespace(bus="ahci", accel="tcg", cpus=4, block_stats=True)
            for name, enabled, disk in (("write", True, root / "scratch.img"),
                                        ("setup", False, None),
                                        ("ordinary", False, root / "scratch.img")):
                folder = root / name
                if name == "ordinary":
                    args.block_stats = False

                def subprocess_fixture(argv, **kwargs):
                    self.assertTrue(kwargs["check"])
                    self.assertEqual("--block-stats-file" in argv, enabled)
                    if enabled:
                        index = argv.index("--block-stats-file")
                        self.assertEqual(argv[index + 1], str(folder / bench.BLOCK_STATS_FILE))
                    (folder / "metadata.json").write_text("{}", encoding="utf-8")
                    (folder / "qemu-serial.full.log").write_text("serial", encoding="utf-8")

                with patch.object(bench.subprocess, "run", side_effect=subprocess_fixture):
                    self.assertEqual(bench.run_phase(args, root / "smoke.iso", folder, {}, disk),
                                     ("serial", {}))

    def test_cli_combines_guest_fsync_and_scoped_qmp_deltas(self):
        with tempfile.TemporaryDirectory() as temporary:
            output = Path(temporary) / "results"

            def boot_fixture(argv, **kwargs):
                folder = Path(argv[argv.index("--workdir") + 1])
                mode = folder.name
                serial = "setup success" if mode == "setup" else sequential_serial(mode, (6, 6))
                (folder / "qemu-serial.full.log").write_text(serial, encoding="utf-8")
                (folder / "metadata.json").write_text("{}", encoding="utf-8")
                if mode != "setup":
                    raw = Path(argv[argv.index("--block-stats-file") + 1])
                    raw.write_text(json.dumps(block_report("ide0-hd0", flush_operations=7)),
                                   encoding="utf-8")

            argv = ["dunitfs_bench.py", "--output", str(output), "--block-stats"]
            with patch.object(sys, "argv", argv), patch.object(bench.subprocess, "run", side_effect=boot_fixture):
                bench.main()
            report = json.loads((output / "results.json").read_text(encoding="utf-8"))
            self.assertNotIn("block_stats", report["setup"])
            self.assertEqual(report["write"]["chunks"]["4096"]["median_fsync_ns"], 103)
            for mode in ("write", "read"):
                self.assertEqual(report[mode]["block_stats"]["delta"]["flush_operations"], 7)
                self.assertTrue((output / mode / bench.BLOCK_STATS_FILE).is_file())


if __name__ == "__main__":
    unittest.main()
