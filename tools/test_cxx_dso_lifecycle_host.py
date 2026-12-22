#!/usr/bin/env python3
"""Verify the runtime receipt and ELF lifecycle gates independently of QEMU."""

import json
from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent / "sdk/runtime"))
import prepare_cxx_dso_lifecycle as smoke


class LifecycleHostTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.directory = Path(temp.name).resolve()
        self.package = self.directory / "fixture"
        (self.package / "lib").mkdir(parents=True)
        self.library = self.package / "lib" / smoke.ABI
        self.library.write_bytes(b"fixture library")
        self.receipt = self.package / "build.json"
        self.inputs = {"lib/libc.so": "musl hash"}
        self.record = {
            "target": smoke.sdk.TARGET, "llvm_version": smoke.SOURCE_VERSION,
            "source_sha256": smoke.SOURCE_SHA256, "sysroot_inputs": self.inputs,
            "soname": smoke.ABI, "abi_sha256": smoke.sdk.digest(self.library),
            "unwind_sha256": "pinned unwind",
        }
        self.receipt.write_text(json.dumps(self.record))

    def verify(self):
        return smoke.verify_runtime(self.package, smoke.ABI, "abi_sha256", self.inputs,
                                    dependencies={"unwind_sha256": "pinned unwind"})

    def test_receipt_requires_same_toolchain_musl_library_and_unwind(self):
        self.assertEqual(self.verify(), (self.library, self.record["abi_sha256"]))
        for key in ("target", "llvm_version", "source_sha256", "sysroot_inputs",
                    "soname", "abi_sha256", "unwind_sha256"):
            with self.subTest(key=key):
                self.receipt.write_text(json.dumps({**self.record, key: "different value"}))
                with self.assertRaisesRegex(ValueError, "runtime provenance mismatch"):
                    self.verify()
        self.receipt.write_text(json.dumps(self.record))
        self.library.write_bytes(b"modified library")
        with self.assertRaisesRegex(ValueError, "runtime provenance mismatch"):
            self.verify()

    def test_receipt_and_library_cannot_escape_package(self):
        for file in (self.receipt, self.library):
            with self.subTest(file=file.name):
                original = self.directory / file.name
                file.rename(original)
                file.symlink_to(original)
                try:
                    with self.assertRaisesRegex(ValueError, "escaping runtime input"):
                        self.verify()
                finally:
                    file.unlink()
                    original.rename(file)

    def test_constructor_array_is_single_native_pointer(self):
        table = " 0xc (INIT_ARRAY) 0x3000\n 0xd (INIT_ARRAYSZ) 8 (bytes)\n"
        smoke.require_init_array(table)
        for malformed in (table.splitlines()[1], table.replace("8 (bytes)", "16 (bytes)"), table * 2):
            with self.subTest(malformed=malformed):
                with self.assertRaisesRegex(ValueError, "DT_INIT_ARRAY"):
                    smoke.require_init_array(malformed)


if __name__ == "__main__":
    unittest.main()
