#!/usr/bin/env python3
import hashlib
import os
from pathlib import Path
import tempfile
import unittest
from verify_diagnostic_stage import load_manifest, open_regular, relative_parts, verify_stage


class StageGate(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.root = Path(self.temp.name)
        self.stage = self.root / "stage"
        self.stage.mkdir()
        self.file = self.stage / "commit" / "file.bin"
        self.file.parent.mkdir()
        self.file.write_bytes(b"abc")
        self.data = {"entries": [{"staging_relative": "commit/file.bin", "bytes": 3,
                  "sha256": hashlib.sha256(b"abc").hexdigest()}], "total_payload_bytes": 3}

    def tearDown(self):
        self.temp.cleanup()

    def test_exact_membership_and_content(self):
        self.assertEqual(verify_stage(self.stage, self.data)["bytes"], 3)

    def test_same_length_mutation(self):
        self.file.write_bytes(b"aac")
        with self.assertRaisesRegex(ValueError, "digest"):
            verify_stage(self.stage, self.data)

    def test_overlong_and_truncated(self):
        for value in (b"abcd", b"ab"):
            self.file.write_bytes(value)
            with self.assertRaisesRegex(ValueError, "length"):
                verify_stage(self.stage, self.data)

    def test_extra_missing_and_directory(self):
        extra = self.stage / "extra"
        extra.write_bytes(b"bad")
        with self.assertRaisesRegex(ValueError, "unlisted"):
            verify_stage(self.stage, self.data)
        extra.unlink()
        extra.mkdir()
        with self.assertRaisesRegex(ValueError, "unlisted"):
            verify_stage(self.stage, self.data)
        extra.rmdir()
        self.file.unlink()
        with self.assertRaisesRegex(ValueError, "missing"):
            verify_stage(self.stage, self.data)

    def test_symlink_and_fifo(self):
        target = self.root / "outside"
        target.write_bytes(b"abc")
        self.file.unlink()
        self.file.symlink_to(target)
        with self.assertRaisesRegex(ValueError, "nonregular"):
            verify_stage(self.stage, self.data)
        self.file.unlink()
        os.mkfifo(self.file)
        with self.assertRaisesRegex(ValueError, "nonregular"):
            verify_stage(self.stage, self.data)

    def test_open_refuses_symlink_ancestor(self):
        (self.stage / "alias").symlink_to(self.file.parent)
        fd = os.open(self.stage, os.O_RDONLY | os.O_DIRECTORY)
        try:
            with self.assertRaises(OSError):
                open_regular(fd, "alias/file.bin")
        finally:
            os.close(fd)

    def test_manifest_digest_type_size_and_path(self):
        source = Path(__file__).with_name("diagnostic-firmware-public.json")
        self.assertEqual(len(load_manifest(source)["entries"]), 75)
        forged = self.root / "forged.json"
        forged.write_bytes(source.read_bytes() + b" ")
        with self.assertRaisesRegex(ValueError, "content"):
            load_manifest(forged)
        forged.write_bytes(b"x" * (256 * 1024 + 1))
        with self.assertRaisesRegex(ValueError, "size"):
            load_manifest(forged)
        forged.unlink()
        forged.symlink_to(source)
        with self.assertRaises(OSError):
            load_manifest(forged)
        for unsafe in ("", "/abs", "a/../b", "a//b", "a/./b", "a\\b"):
            with self.subTest(path=unsafe), self.assertRaises(ValueError):
                relative_parts(unsafe)


if __name__ == "__main__":
    unittest.main()
