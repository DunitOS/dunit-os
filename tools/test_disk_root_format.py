#!/usr/bin/env python3
"""Check installed Minimal image seeds without opening a device or booting QEMU."""

from contextlib import ExitStack, contextmanager, redirect_stderr, redirect_stdout
import hashlib
import io
from pathlib import Path
import struct
import tempfile
import unittest
from unittest.mock import patch
import zlib

from install_disk import archive_entries, format_dunitfs, main, write_all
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
        # SHA-256 of this exact partition emitted by the pre-v3 formatter.
        self.assertEqual(hashlib.sha256(part).hexdigest(),
                         "f57589580c28fb61b9268b9e420d6806c03ecca77cdee8e3e6e4e6ce2dfc490e")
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
        self.assertEqual(hashlib.sha256(part).hexdigest(),
                         "23815e5fda2ee5c76dd013b29c07a8330cd372131bfdbd0f3377a910ade21c4b")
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

    def test_v3_empty_format_matches_independent_golden_sectors(self):
        # 4097 sectors require two bitmap blocks, 514 blocks per slot, and
        # reserve blocks 0..1029. The golden header does not use formatter
        # constants or encoder functions.
        prefix = bytes.fromhex(
            "44554e4954465333030000000002000001100000000000000100000000000000"
            "0000000000040000000100000200000002020000060000007800000000000000"
            "020000000000000004020000000000000604000000000000b2db52e9"
        )
        header = prefix.ljust(508, b"\0") + bytes.fromhex("ad6a258f")
        active = (b"\xff" * 128 + b"\x3f").ljust(514 * 512, b"\0")
        original = b"\xe7" * (4103 * 512)
        self.image.write_bytes(original)
        format_dunitfs(self.image, 3, 4097, version=3)
        image = self.image.read_bytes()
        self.assertEqual(image[:3 * 512], original[:3 * 512])
        self.assertEqual(image[3 * 512:5 * 512], header * 2)
        self.assertEqual(image[5 * 512:519 * 512], active)
        self.assertEqual(image[519 * 512:1033 * 512], bytes(514 * 512))
        self.assertEqual(image[1033 * 512:], original[1033 * 512:])

    def test_v3_uses_entire_node_table_and_rejects_one_more(self):
        # Six directory records plus 1018 files occupy all 1024 records.
        entries = {f"/app/n{i:04}": i.to_bytes(4, "little") for i in range(1018)}
        self.image.write_bytes(bytes(4097 * 512))
        format_dunitfs(self.image, 0, 4097, entries, version=3)
        image = self.image.read_bytes()
        table = image[4 * 512:516 * 512]
        observed = {}
        for at in range(0, len(table), 256):
            row = table[at:at + 256]
            self.assertEqual(row[0], 1)
            self.assertEqual(struct.unpack_from("<I", row, 252)[0], zlib.crc32(row[:252]))
            n = struct.unpack_from("<H", row, 128)[0]
            name = row[132:132 + n].decode()
            if row[1] == 1:
                size, = struct.unpack_from("<Q", row, 8)
                extent, blocks = struct.unpack_from("<QQ", row, 32)
                self.assertEqual((row[4], size, blocks), (1, 4, 1))
                self.assertGreaterEqual(extent, 1030)
                offset = extent * 512
                observed["/" + name] = image[offset:offset + size]
            else:
                self.assertEqual(row[1], 2)
        self.assertEqual(observed, entries)
        self.assertEqual(table[-256 + 132:-256 + 135], b"tmp")
        with self.assertRaisesRegex(RuntimeError, "node limit"):
            format_dunitfs(self.image, 0, 4097, {**entries, "/app/n1018": b""}, version=3)
        self.assertEqual(self.image.read_bytes(), image)

    def test_v3_partition_bounds_before_allocation(self):
        cases = [
            # Current shared kernel/host v3 maximum is 16 GiB (2**25
            # 512-byte blocks). One additional block must fail before
            # creating a bitmap or inspecting the short regular image.
            (0, 2**25 + 1, None, "16 GiB"),
            (0, 1028, None, "too small"),
            (-1, 1029, None, "too small"),
            (0, 1029, {"/app/probe": b"a" * 513}, "capacity"),
            (0, 1029, None, "beyond regular image"),
        ]
        for start, blocks, entries, message in cases:
            with self.subTest(message=message):
                with patch("install_disk.bytearray", create=True) as allocation:
                    with self.assertRaisesRegex(RuntimeError, message):
                        format_dunitfs(self.image, start, blocks, entries, version=3)
                    allocation.assert_not_called()
        with self.assertRaisesRegex(RuntimeError, "unsupported DunitFS version"):
            format_dunitfs(self.image, 0, 128, version=4)
        link = self.image.with_suffix(".symlink")
        link.symlink_to(self.image)
        with self.assertRaisesRegex(RuntimeError, "regular image"):
            format_dunitfs(link, 0, 1029, version=3)
        self.assertEqual(self.image.read_bytes(), self.disk_bytes)

    def test_v3_accepts_8_gib_partition_in_sparse_image(self):
        # Preserve the old supported geometry as a separate regression.
        with self.image.open("wb") as disk:
            disk.truncate(8 * 1024**3)
        format_dunitfs(self.image, 0, 2**24, version=3)
        with self.image.open("rb") as disk:
            header = disk.read(512)
            self.assertEqual(header[:8], b"DUNITFS3")
            self.assertEqual(struct.unpack_from("<Q", header, 16), (2**24,))
            self.assertEqual(struct.unpack_from("<II", header, 44), (4096, 4608))
            self.assertEqual(struct.unpack_from("<3Q", header, 64), (2, 4610, 9218))
            self.assertEqual(disk.read(512), header)
        self.assertEqual(self.image.stat().st_size, 8 * 1024**3)

    def test_v3_accepts_exact_16_gib_partition_in_sparse_image(self):
        # Sparse fixture allocates only formatter metadata. Do not read the
        # whole 16 GiB file or weaken the exact geometry assertions.
        with self.image.open("wb") as disk:
            disk.truncate(16 * 1024**3)
        format_dunitfs(self.image, 0, 2**25, version=3)
        with self.image.open("rb") as disk:
            header = disk.read(512)
            self.assertEqual(header[:8], b"DUNITFS3")
            self.assertEqual(struct.unpack_from("<Q", header, 16), (2**25,))
            self.assertEqual(struct.unpack_from("<II", header, 44), (8192, 8704))
            self.assertEqual(struct.unpack_from("<3Q", header, 64), (2, 8706, 17410))
            self.assertEqual(disk.read(512), header)
        self.assertEqual(self.image.stat().st_size, 16 * 1024**3)

    def test_v3_format_oom_does_not_write(self):
        size = 1029 * 512  # Minimum possible volume; one usable data block.
        original = b"\xe7" * size
        self.image.write_bytes(original)
        with patch("install_disk.bytearray", side_effect=MemoryError, create=True):
            with self.assertRaises(MemoryError):
                format_dunitfs(self.image, 0, 1029, version=3)
        self.assertEqual(self.image.read_bytes(), original)
        format_dunitfs(self.image, 0, 1029, version=3)
        self.assertEqual(self.image.stat().st_size, size)

    def test_v3_cli_rejects_conflicting_options_and_unsupported_sizes_early(self):
        cases = [
            ([], "requires --disk-root"),
            (["--disk-root"], "stock Minimal"),
            (["--disk-root", "--profile", "minimal", "--esp-image-only"], "stock Minimal"),
            (["--disk-root", "--profile", "minimal", "--initrd-overlay", "overlay"],
             "stock Minimal"),
            (["--disk-root", "--profile", "minimal", "--config", "config"], "stock Minimal"),
            (["--disk-root", "--profile", "minimal", "--image-size-mib", "191"], "192 MiB"),
            # 177 MiB fixed prefix plus 16 GiB data cap = 16561 MiB.
            # The first unsupported whole-MiB size must fail before build.
            (["--disk-root", "--profile", "minimal", "--image-size-mib", "16562"], "16 GiB"),
        ]
        for flags, message in cases:
            with self.subTest(flags=flags):
                argv = ["install_disk.py", str(self.image), "--yes-i-know-this-erases-the-disk",
                        "--data-fs-version", "3", *flags]
                with patch("sys.argv", argv), patch("install_disk.require_tools") as tools:
                    with self.assertRaisesRegex(RuntimeError, message):
                        main()
                    tools.assert_not_called()
        argv[4] = "2"
        with patch("sys.argv", argv), redirect_stderr(io.StringIO()):
            with self.assertRaises(SystemExit) as error:
                main()
            self.assertEqual(error.exception.code, 2)
        self.assertEqual(self.image.read_bytes(), self.disk_bytes)

    def test_v3_cli_accepts_exact_supported_whole_mib_boundary_before_tools(self):
        argv = ["install_disk.py", str(self.image), "--yes-i-know-this-erases-the-disk",
                "--data-fs-version", "3", "--disk-root", "--profile", "minimal",
                "--image-size-mib", "16561", "--no-build"]
        # Stop exactly at the external-tools gate. No huge image is staged
        # and no toolchain runs, but the boundary must pass argument checks.
        with patch("sys.argv", argv), patch("install_disk.require_tools",
                                             side_effect=RuntimeError("reached tools gate")) as tools, \
                patch("install_disk.subprocess.run") as build:
            with self.assertRaisesRegex(RuntimeError, "^reached tools gate$"):
                main()
            tools.assert_called_once()
            build.assert_not_called()
        self.assertEqual(self.image.read_bytes(), self.disk_bytes)

    @contextmanager
    def staged_cli(self, version, ranges=None):
        """Fake only external installer tools; use real publication/format writes."""
        self.archive.write_bytes(pack([("/app/probe", b"a")]))
        argv = ["install_disk.py", str(self.image), "--profile", "minimal", "--disk-root",
                "--image-size-mib", "192", "--no-build", "--yes-i-know-this-erases-the-disk"]
        if version == 3:
            argv += ["--data-fs-version", "3"]

        def inspect_staged(staged, disk_root, *, expanded_system):
            self.assertTrue(disk_root)
            # Original legacy CLI cases may not silently ingest the newer
            # expanded-System partition layout.
            self.assertIs(expanded_system, False)
            self.assertTrue(staged.is_file())
            self.assertEqual(staged.parent.parent, self.image.parent)
            self.assertEqual(self.image.read_bytes(), self.disk_bytes)

        with ExitStack() as stack:
            stack.enter_context(patch("sys.argv", argv))
            stack.enter_context(redirect_stdout(io.StringIO()))
            for name in ("require_tools", "validate_payload", "set_partition_type_guid",
                         "format_esp", "copy_boot_files", "run"):
                stack.enter_context(patch("install_disk." + name))
            for name, result in (
                ("build_initrd", self.archive),
                ("partition_ranges", ranges if ranges is not None else {
                    1: (2048, 294912), 2: (296960, 65536), 3: (362496, 30687),
                }),
            ):
                stack.enter_context(patch("install_disk." + name, return_value=result))
            stack.enter_context(patch("install_disk.partition_disk", side_effect=inspect_staged))
            yield

    def test_cli_only_upgrades_data_and_publishes_staged_file(self):
        for version in (2, 3):
            with self.subTest(data_version=version):
                self.image.write_bytes(self.disk_bytes)
                with self.staged_cli(version):
                    self.assertEqual(main(), 0)
                with self.image.open("rb") as image:
                    image.seek(296960 * 512)
                    self.assertEqual(image.read(8), b"DUNITFS2")
                    image.seek(362496 * 512)
                    self.assertEqual(image.read(8), f"DUNITFS{version}".encode())
                self.assertEqual(self.image.stat().st_size, 192 * 1024**2)
                self.assertEqual(list(self.image.parent.glob(".dunit-root-*")), [])

    def test_v3_cli_rejects_bad_gpt_without_publishing(self):
        base = {1: (2048, 294912), 2: (296960, 65536)}
        for part, message in ((None, "layout"), ((362495, 1), "bounds"),
                              ((362496, 30688), "bounds"), ((362496, 1028), "too small")):
            with self.subTest(part=part):
                ranges = base.copy()
                if part:
                    ranges[3] = part
                with self.staged_cli(3, ranges), patch("install_disk.format_dunitfs") as formatter:
                    with self.assertRaisesRegex(RuntimeError, message):
                        main()
                    formatter.assert_not_called()
                self.assertEqual(self.image.read_bytes(), self.disk_bytes)
                self.assertEqual(list(self.image.parent.glob(".dunit-root-*")), [])

    def test_v3_cli_write_or_final_sync_failure_preserves_destination(self):
        def fail_data_write(disk, data):
            if disk.tell() == 362496 * 512:
                disk.write(data[:12])  # Genuine partial write in the staged image.
                raise OSError("incomplete disk image write")
            write_all(disk, data)

        with self.staged_cli(3), patch("install_disk.write_all", side_effect=fail_data_write):
            with self.assertRaisesRegex(OSError, "incomplete disk image write"):
                main()
        self.assertEqual(self.image.read_bytes(), self.disk_bytes)

        with self.staged_cli(3), patch("install_disk.os.fsync",
                                        side_effect=[None, None, None, OSError("final sync")]):
            with self.assertRaisesRegex(OSError, "final sync"):
                main()
        self.assertEqual(self.image.read_bytes(), self.disk_bytes)
        self.assertEqual(list(self.image.parent.glob(".dunit-root-*")), [])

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

    def test_scoped_live_catalog_never_seeds_legacy_system_authority(self):
        import json
        from image_profile import load_profile
        metadata = (json.dumps(load_profile("minimal"), sort_keys=True) + "\n").encode()
        entries = [
            ("/app/dsh", b"ordinary"),
            ("/app/init", b"boot-only"),
            ("/system/libexec/netd", b"boot-only"),
            ("/system/boot-services/netd.toml", b"boot-only"),
            ("/system/share/dunit-image.json", metadata),
        ]
        self.archive.write_bytes(pack(entries))
        self.assertEqual(archive_entries(self.archive), {
            "/app/dsh": b"ordinary", "/system/share/dunit-image.json": metadata,
        })
        for bad in (
            entries + [("/system/libexec/other", b"x")],
            entries[:-1] + [("/system/share/dunit-image.json", b"{}")],
            entries[:2] + entries[3:],
        ):
            self.archive.write_bytes(pack(bad))
            with self.assertRaisesRegex(RuntimeError, "boot-authority"):
                archive_entries(self.archive)

    def test_rejects_truncated_and_trailing_archive_bytes(self):
        clean = pack([("/app/probe", b"a")])
        for bad in (clean[:-1], clean + b"x", clean[:18]):
            self.archive.write_bytes(bad)
            with self.assertRaises(RuntimeError):
                archive_entries(self.archive)


if __name__ == "__main__":
    unittest.main()
