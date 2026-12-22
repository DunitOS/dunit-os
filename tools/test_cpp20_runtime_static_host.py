#!/usr/bin/env python3
"""Host regressions for the opt-in static C++20 SDK runtime profile."""

import json
from pathlib import Path
import struct
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent / "sdk"))
import dunit_cxx_runtime as runtime


class RuntimeProfileTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.work = Path(temporary.name)
        self.kit = self.work / "first kit"
        self.sdk = self.kit / "SDK"
        self.sysroot = self.sdk / "sysroot"
        self.resources = self.kit / "LLVM/include"
        self.profile = self.kit / "profiles/runtime.json"
        self.profile.parent.mkdir(parents=True)
        self.packages = {name: self.kit / "packages" / name for name in runtime.ARCHIVES}

        elf = bytearray(64)
        elf[:7] = b"\x7fELF\x02\x01\x01"
        struct.pack_into("<HH", elf, 16, 1, 62)
        for name in ("crt1.o", "crti.o", "crtn.o"):
            self.write(self.sysroot / "lib" / name, bytes(elf))
        self.write(self.sysroot / "lib/libc.a", b"!<arch>\n")
        for name in ("stdio.h", "string.h", "dunit/syscall.h"):
            self.write(self.sysroot / "include" / name, b"/* fixture */\n")
        self.write(self.sdk / "sdk-manifest.json", b"{}\n")
        self.write(self.resources / "stddef.h", b"/* fixture */\n")
        for name in ("vector", "string", "charconv"):
            self.write(self.packages["libcxx"] / "include/c++/v1" / name, b"/* fixture */\n")
        self.write(self.packages["libcxx"] / "include/c++/v1/__config_site",
                   b"#define _LIBCPP_ABI_VERSION 1\n#define _LIBCPP_HAS_MUSL_LIBC 1\n")
        inputs = runtime.bootstrap.sysroot_inputs(self.sysroot, pie=False)
        archives = {name: self.packages[name] / relative for name, relative in runtime.ARCHIVES.items()}
        for name, archive in archives.items():
            self.write(archive, b"!<arch>\n" + name.encode())
        hashes = {name: runtime.bootstrap.digest(archive) for name, archive in archives.items()}
        self.receipts = {}
        for name in runtime.ARCHIVES:
            receipt = {"target": runtime.bootstrap.TARGET, "llvm_version": runtime.bootstrap.LLVM_VERSION,
                       "source_sha256": runtime.source_sha256(), "archive_sha256": hashes[name]}
            if name != "builtins":
                receipt["sysroot_inputs"] = inputs
            if name in ("libcxx", "libcxxabi"):
                receipt.update(builtins_sha256=hashes["builtins"], unwind_sha256=hashes["libunwind"])
            if name == "libcxx":
                receipt["cxxabi_sha256"] = hashes["libcxxabi"]
            self.receipts[name] = receipt
            self.update_receipt(name)

    @staticmethod
    def write(path, data):
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)

    def update_receipt(self, name):
        self.write(self.packages[name] / "build.json", json.dumps(self.receipts[name]).encode())

    def generate(self):
        return runtime.emit_profile(self.profile, self.sysroot, self.packages, self.resources)

    def test_move_sdk_profile_and_packages_together(self):
        self.generate()
        raw = self.profile.read_text()
        self.assertNotIn(str(self.kit), raw)
        relocated = self.work / "relocated kit with spaces"
        self.kit.rename(relocated)
        sysroot, packages, archives, headers = runtime.load_profile(
            relocated / "profiles/runtime.json", relocated / "LLVM/include")
        self.assertEqual(sysroot, relocated / "SDK/sysroot")
        self.assertEqual(packages["libcxx"], relocated / "packages/libcxx")
        self.assertEqual(archives["libcxxabi"], packages["libcxxabi"] / "lib/libc++abi.a")
        self.assertEqual(headers, packages["libcxx"] / "include/c++/v1")

    def test_generation_rejects_mismatched_runtime_chain_or_target(self):
        correct = self.receipts["libcxx"]["cxxabi_sha256"]
        self.receipts["libcxx"]["cxxabi_sha256"] = "0" * 64
        self.update_receipt("libcxx")
        with self.assertRaisesRegex(ValueError, "does not match the pinned static package chain: libcxx"):
            self.generate()
        self.receipts["libcxx"]["cxxabi_sha256"] = correct
        self.update_receipt("libcxx")
        self.receipts["libunwind"]["target"] = "x86_64-linux"
        self.update_receipt("libunwind")
        with self.assertRaisesRegex(ValueError, "does not match the pinned static package chain: libunwind"):
            self.generate()
        self.assertFalse(self.profile.exists())

    def test_load_rejects_stale_headers_even_outside_small_sysroot_sample(self):
        self.generate()
        for header in (self.sysroot / "include/new.h", self.resources / "extra.h",
                       self.packages["libcxx"] / "include/c++/v1/new-header"):
            with self.subTest(header=header):
                self.write(header, b"added")
                with self.assertRaisesRegex(ValueError, "runtime profile inputs changed"):
                    runtime.load_profile(self.profile, self.resources)
                header.unlink()

    def test_load_rejects_modified_archive_or_receipt(self):
        self.generate()
        receipt = self.packages["builtins"] / "build.json"
        before = receipt.read_bytes()
        receipt.write_bytes(before + b"\n")
        with self.assertRaisesRegex(ValueError, "runtime profile inputs changed"):
            runtime.load_profile(self.profile, self.resources)
        receipt.write_bytes(before)
        archive = self.packages["builtins"] / runtime.ARCHIVES["builtins"]
        archive.write_bytes(archive.read_bytes() + b"bad")
        with self.assertRaisesRegex(ValueError, "pinned static package chain: builtins"):
            runtime.load_profile(self.profile, self.resources)

    def test_sealed_sdk_package_and_input_paths_cannot_be_written(self):
        for path in (self.sdk / "runtime.json", self.sysroot / "runtime.json",
                     self.packages["builtins"] / "runtime.json"):
            with self.subTest(path=path):
                with self.assertRaisesRegex(ValueError, "output must not replace an input"):
                    runtime.emit_profile(path, self.sysroot, self.packages, self.resources)
                self.assertFalse(path.exists())
        self.generate()
        with self.assertRaisesRegex(ValueError, "profile already exists"):
            self.generate()
        with self.assertRaisesRegex(ValueError, "output must not replace an input"):
            runtime.writable_output(self.profile, self.sysroot, self.packages, (self.profile,))

    def test_absolute_runtime_path_and_redirected_headers_rejected(self):
        self.generate()
        data = json.loads(self.profile.read_text())
        data["packages"]["libcxx"] = str(self.packages["libcxx"])
        self.profile.write_text(json.dumps(data))
        with self.assertRaisesRegex(ValueError, "requires relative directory paths"):
            runtime.load_profile(self.profile, self.resources)
        header = self.packages["libcxx"] / "include/c++/v1/redirected.h"
        header.symlink_to(self.resources / "stddef.h")
        with self.assertRaisesRegex(ValueError, "unsupported header tree entry"):
            runtime.emit_profile(self.profile.with_name("second.json"), self.sysroot, self.packages,
                                 self.resources)


if __name__ == "__main__":
    unittest.main()
