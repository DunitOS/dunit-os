#!/usr/bin/env python3
"""Check installed Minimal image seeds without opening a device or booting QEMU."""

import io
from pathlib import Path
import struct
import tempfile
import unittest
import zlib

from install_disk import archive_entries, format_dunitfs, write_all
from pack_initrd import pack


class DiskRootFormatTest(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="dunit-diskroot-format-")
        self.addCleanup(self.temp.cleanup)
        self.image = Path(self.temp.name) / "fixture.img"
        self.disk_bytes = b"\xe7" * (512 * 256)
        self.image.write_bytes(self.disk_bytes)
        self.archive = Path(self.temp.name) / "fixture.arc"

    def test_partial_disk_write_is_completed_or_fails(self):
        class PartialDisk(io.BytesIO):
            def write(self, data):
                return super().write(data[:3])

        class StalledDisk(io.BytesIO):
            def write(self, data):
                return 0

        target = PartialDisk()
        write_all(target, b"full fixture payload")
        self.assertEqual(target.getvalue(), b"full fixture payload")
        with self.assertRaisesRegex(OSError, "incomplete disk image write"):
            write_all(StalledDisk(), b"fixture")

    def test_seeded_node_extent_and_superblocks(self):
        data = b"program" * 91
        self.archive.write_bytes(pack([("/app/probe", data), ("/assets/empty", b"")]))
        format_dunitfs(self.image, 3, 128, archive_entries(self.archive))
        disk = self.image.read_bytes()
        self.assertEqual(self.disk_bytes[:3 * 512], disk[:3 * 512])
        self.assertEqual(self.disk_bytes[131 * 512:], disk[131 * 512:])
        part = disk[3 * 512:131 * 512]
        primary = part[:512]
        self.assertEqual(primary, part[512:1024])
        self.assertEqual(primary[:8], b"DUNITFS2")
        self.assertEqual(struct.unpack_from("<Q", primary, 24), (1,))
        self.assertEqual(struct.unpack_from("<I", primary, 508)[0], zlib.crc32(primary[:508]))
        slot0, slot1, data_start = struct.unpack_from("<3Q", primary, 64)
        slot = part[slot0 * 512:slot1 * 512]
        self.assertEqual(struct.unpack_from("<I", primary, 88)[0], zlib.crc32(slot))
        self.assertFalse(any(part[slot1 * 512:data_start * 512]))
        self.assertEqual([bool(slot[i // 8] & (1 << (i % 8))) for i in range(128)],
                         [i < data_start + 2 for i in range(128)])
        nodes = {}
        for at in range(512, len(slot), 256):
            row = slot[at:at + 256]
            if not row[0]:
                continue
            size, = struct.unpack_from("<H", row, 128)
            nodes[row[132:132 + size]] = row
            self.assertEqual(struct.unpack_from("<I", row, 252)[0], zlib.crc32(row[:252]))
        self.assertEqual(set(nodes), {b"app", b"app/probe", b"assets", b"assets/empty",
                                      b"dev", b"tmp", b"persist", b"system"})
        probe = nodes[b"app/probe"]
        self.assertEqual((probe[1], probe[4]), (1, 1))
        self.assertEqual(struct.unpack_from("<Q", probe, 8), (len(data),))
        self.assertEqual(struct.unpack_from("<QQ", probe, 32), (data_start, 2))
        self.assertEqual(part[data_start * 512:(data_start + 2) * 512], data.ljust(1024, b"\0"))
        self.assertEqual((nodes[b"assets/empty"][1], nodes[b"assets/empty"][4]), (1, 0))

    def test_empty_legacy_formatter(self):
        format_dunitfs(self.image, 3, 128)
        part = self.image.read_bytes()[3 * 512:131 * 512]
        slot0, slot1, _ = struct.unpack_from("<3Q", part, 64)
        self.assertFalse(any(part[slot0 * 512 + 512:slot1 * 512]))

    def test_geometry_and_payload_limits_fail_before_writing(self):
        cases = [
            (32, {"/app/probe": b"a"}, "too small"),
            (128, {"/app/probe": b"a" * (512 * 61)}, "capacity"),
            (128, {f"/app/{i}": b"a" for i in range(60)}, "node limit"),
            (128, {"/app/../probe": b"a"}, "invalid System path"),
            (128, {"/app/a": b"", "/app/a/b": b""}, "both file and directory"),
            (128, {"/app/" + "a" * 65: b""}, "invalid System path"),
        ]
        for blocks, entries, message in cases:
            with self.subTest(message=message):
                with self.assertRaisesRegex(RuntimeError, message):
                    format_dunitfs(self.image, 3, blocks, entries)
                self.assertEqual(self.disk_bytes, self.image.read_bytes())
        with self.assertRaisesRegex(RuntimeError, "beyond regular image"):
            format_dunitfs(self.image, 200, 128, {"/app/probe": b"a"})
        self.assertEqual(self.disk_bytes, self.image.read_bytes())

    def test_rejects_archive_source_with_non_ordinary_code_or_bad_entries(self):
        for entries, error in [
            ([("/app/init", b"a")], "boot-authority"),
            ([("/system/libexec/init", b"a")], "boot-authority"),
            ([("/persist/move", b"a")], "unexpected"),
            ([("/app/probe", b"a"), ("/app/probe", b"b")], "duplicate"),
            ([("/assets/only", b"a")], "no runnable"),
        ]:
            with self.subTest(error=error):
                self.archive.write_bytes(pack(entries))
                with self.assertRaisesRegex(RuntimeError, error):
                    archive_entries(self.archive)

    def test_rejects_truncated_and_trailing_archive_bytes(self):
        clean = pack([("/app/probe", b"a")])
        for bad in (clean[:-1], clean + b"x", clean[:18]):
            self.archive.write_bytes(bad)
            with self.assertRaises(RuntimeError):
                archive_entries(self.archive)


if __name__ == "__main__":
    unittest.main()
