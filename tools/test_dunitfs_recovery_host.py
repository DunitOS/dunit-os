#!/usr/bin/env python3
"""Exercise the recovery harness's boot-vs-command write scope without QEMU."""

import json
from pathlib import Path
import tempfile
import unittest

from test_dunitfs_recovery import WRITE_COUNTERS, readback_prefix_write


PARTITIONS = ((296960, 65536), (362496, 161760))
BIOS = "bios-ahci"
UEFI = "uefi-virtio"


def sample(**changed):
    stats = dict.fromkeys(WRITE_COUNTERS, 0)
    stats.update(changed)
    return stats


def one_write(lba):
    return sample(wr_operations=1, wr_bytes=512, wr_highest_offset=(lba + 1) * 512)


class ReadbackWriteScope(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory(prefix="dunit-recovery-stats-")
        self.addCleanup(temporary.cleanup)
        self.stats = Path(temporary.name) / "block-stats.json"

    def verdict(self, lane, before, after, partitions=PARTITIONS):
        device = "ide0-hd0" if lane == BIOS else "dunitboot"
        # The writable pflash node is deliberately noisy. Write-accounting
        # assertions must be scoped to the guest disk, not every QMP device.
        rows = lambda stats: [{"device": device, "stats": stats},
                              {"device": "pflash1", "stats": one_write(6)}]
        self.stats.write_text(json.dumps({"before_commands": rows(before), "after_commands": rows(after)}),
                              encoding="utf-8")
        return readback_prefix_write(self.stats, lane, partitions)

    def test_no_writes_allowed_on_either_boot_disk(self):
        for lane in (BIOS, UEFI):
            with self.subTest(lane=lane):
                self.assertEqual(self.verdict(lane, sample(), sample()), 0)

    def test_exact_bios_precommand_mbr_write_allowed(self):
        self.assertEqual(self.verdict(BIOS, one_write(0), one_write(0)), 512)

    def test_bios_mbr_write_during_command_rejected(self):
        with self.assertRaisesRegex(RuntimeError, "performed writes/discards"):
            self.verdict(BIOS, sample(), one_write(0))
        with self.assertRaisesRegex(RuntimeError, "performed writes/discards"):
            self.verdict(BIOS, one_write(0), sample(wr_operations=2, wr_bytes=1024, wr_highest_offset=512))

    def test_different_startup_sector_rejected(self):
        with self.assertRaisesRegex(RuntimeError, "unexpected boot-time"):
            self.verdict(BIOS, one_write(17), one_write(17))

    def test_only_exact_uefi_startup_prefix_write_is_allowed(self):
        valid = sample(wr_operations=1, wr_bytes=4096, wr_highest_offset=4096)
        self.assertEqual(self.verdict(UEFI, valid, valid), 4096)
        for invalid in (one_write(0), dict(valid, wr_bytes=2048), dict(valid, wr_highest_offset=4608),
                        dict(valid, wr_operations=2)):
            with self.subTest(invalid=invalid):
                with self.assertRaisesRegex(RuntimeError, "unexpected boot-time"):
                    self.verdict(UEFI, invalid, invalid)
        with self.assertRaisesRegex(RuntimeError, "performed writes/discards"):
            self.verdict(UEFI, sample(), valid)
        with self.assertRaisesRegex(RuntimeError, "unexpected boot-time"):
            self.verdict(BIOS, valid, valid)

    def test_required_counter_cannot_be_missing_invalid_or_negative(self):
        for field in WRITE_COUNTERS:
            for invalid in (None, "0", -1):
                with self.subTest(field=field, invalid=invalid):
                    before = one_write(0)
                    if invalid is None:
                        del before[field]
                    else:
                        before[field] = invalid
                    with self.assertRaisesRegex(RuntimeError, "missing or invalid"):
                        self.verdict(BIOS, before, one_write(0))

    def test_bios_mbr_shape_cannot_hide_other_write_or_discard_traffic(self):
        for field in ("wr_merged", "failed_wr_operations", "invalid_wr_operations", "unmap_operations",
                      "unmap_bytes", "failed_unmap_operations", "invalid_unmap_operations"):
            with self.subTest(field=field):
                noisy = one_write(0)
                noisy[field] = 1
                with self.assertRaisesRegex(RuntimeError, "unexpected boot-time"):
                    self.verdict(BIOS, noisy, noisy)

    def test_exception_requires_both_partitions_outside_mbr(self):
        with self.assertRaisesRegex(RuntimeError, "beyond the boot prefix"):
            self.verdict(BIOS, one_write(0), one_write(0), partitions=((0, 100), PARTITIONS[1]))


if __name__ == "__main__":
    unittest.main()
