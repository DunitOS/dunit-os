#!/usr/bin/env python3
"""Check the libc++abi dependency receipt and pinned source boundaries."""

import hashlib
import json
from pathlib import Path
import sys
import tarfile
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent / "sdk/runtime"))
import build_compiler_rt as pin
import build_libcxxabi as abi


class CxxAbiRuntimeTests(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.root = Path(work.name)
        self.package = self.root / "unwind"
        self.archive = self.package / abi.UNWIND
        self.archive.parent.mkdir(parents=True)
        self.archive.write_bytes(b"!<arch>\n")
        self.inputs = {"lib/libc.a": "test fixture identity"}
        self.receipt = {
            "target": abi.sdk.TARGET,
            "llvm_version": abi.SOURCE_VERSION,
            "source_sha256": abi.SOURCE_SHA256,
            "archive_sha256": hashlib.sha256(self.archive.read_bytes()).hexdigest(),
            "sysroot_inputs": self.inputs,
        }
        self.write_receipt()

    def write_receipt(self):
        (self.package / "build.json").write_text(json.dumps(self.receipt))

    def test_dependency_binds_archive_and_sysroot(self):
        self.assertEqual(abi.verified_archive(self.package, abi.UNWIND, self.inputs), self.archive)
        with self.assertRaisesRegex(ValueError, "provenance mismatch"):
            abi.verified_archive(self.package, abi.UNWIND, {"lib/libc.a": "changed"})

    def test_dependency_rejects_tampered_bytes_and_wrong_target(self):
        self.archive.write_bytes(b"!<arch>\ntest modification")
        with self.assertRaisesRegex(ValueError, "provenance mismatch"):
            abi.verified_archive(self.package, abi.UNWIND, self.inputs)
        self.receipt.update(archive_sha256=hashlib.sha256(self.archive.read_bytes()).hexdigest(),
                            target="x86_64-linux")
        self.write_receipt()
        with self.assertRaisesRegex(ValueError, "provenance mismatch"):
            abi.verified_archive(self.package, abi.UNWIND, self.inputs)

    def test_dependency_archive_must_remain_inside_its_package(self):
        self.archive.rename(self.root / "outside.a")
        self.archive.symlink_to(self.root / "outside.a")
        with self.assertRaisesRegex(ValueError, "escapes its package"):
            abi.verified_archive(self.package, abi.UNWIND, self.inputs)

    def test_compile_audit_requires_the_actual_sysroot_and_no_host_defaults(self):
        sysroot = self.root / "dunit-sysroot"
        command = (f"clang++ --target={abi.sdk.TARGET} --sysroot={sysroot} --no-default-config "
                   f"-fPIC -nostdinc -isystem {sysroot}/include "
                   "-o cxxabi_static_objects.dir/sample.o -c sample.cpp")
        record = {"command": command, "file": "sample.cpp"}
        self.assertEqual(abi.audit_compile_commands([record], sysroot), 1)
        for wrong in (command.replace(f"--sysroot={sysroot}", "--sysroot=/host"),
                      command.replace("--no-default-config", ""),
                      command.replace(f"-isystem {sysroot}/include", "-isystem /host/include")):
            with self.subTest(wrong=wrong):
                with self.assertRaisesRegex(ValueError, "lacks isolated Dunit sysroot"):
                    abi.audit_compile_commands([{**record, "command": wrong}], sysroot)

    def test_native_tls_requires_one_strong_libc_definition(self):
        for listing, expected in (("", False), (f"{abi.TLS_PROVIDER} T 0 16\n", True)):
            with patch.object(abi.subprocess, "check_output", return_value=listing):
                self.assertEqual(abi.strong_archive_function("llvm-nm", self.archive,
                                                            abi.TLS_PROVIDER, {}), expected)
        for listing in (f"{abi.TLS_PROVIDER} W 0 16\n", f"{abi.TLS_PROVIDER} D 0 16\n",
                        f"{abi.TLS_PROVIDER} T 0 16\n" * 2):
            with patch.object(abi.subprocess, "check_output", return_value=listing):
                with self.assertRaisesRegex(ValueError, "one strong text definition"):
                    abi.strong_archive_function("llvm-nm", self.archive, abi.TLS_PROVIDER, {})

    def test_native_abi_wrapper_requires_one_strong_provider_reference(self):
        wrapper = f"{abi.TLS_ENTRY} T 0 16\n"
        for kind in ("U", "w", "v", ""):
            reference = f"{abi.TLS_PROVIDER} {kind} 0 0\n" if kind else ""
            with patch.object(abi.subprocess, "check_output", side_effect=[wrapper, reference]):
                if kind == "U":
                    abi.verify_tls_archive("llvm-nm", self.archive, True, {})
                else:
                    with self.assertRaisesRegex(ValueError, "does not require the strong"):
                        abi.verify_tls_archive("llvm-nm", self.archive, True, {})
        with patch.object(abi.subprocess, "check_output", return_value=wrapper):
            with self.assertRaisesRegex(ValueError, "does not match"):
                abi.verify_tls_archive("llvm-nm", self.archive, False, {})

    def test_guard_adapter_changes_only_the_exact_pinned_source_line(self):
        source = self.root / abi.TLS_SOURCE
        source.parent.mkdir(parents=True)
        source.write_text("before\n" + abi.TLS_GUARD + "\nafter\n")
        abi.enable_native_tls_wrapper(self.root)
        self.assertEqual(source.read_text(), "before\n" + abi.TLS_GUARD
                         + " || defined(HAVE___CXA_THREAD_ATEXIT_IMPL)\nafter\n")
        with self.assertRaisesRegex(ValueError, "unexpected pinned"):
            abi.enable_native_tls_wrapper(self.root)

    def test_source_extraction_can_opt_into_another_runtime_tree(self):
        archive = self.root / "source.tar.xz"
        paths = ("libcxxabi/CMakeLists.txt", "compiler-rt/README", "unrelated/file")
        with tarfile.open(archive, "w:xz") as source:
            for name in paths:
                source.add(self.archive, arcname=f"{pin.SOURCE_ROOT}/{name}")
        digest = hashlib.sha256(archive.read_bytes()).hexdigest()
        with patch.object(pin, "SOURCE_SHA256", digest):
            tree = pin.extract_source(archive, self.root / "stage", ("libcxxabi",))
        self.assertTrue((tree / paths[0]).is_file())
        self.assertFalse((tree / paths[1]).exists())
        self.assertFalse((tree / paths[2]).exists())


if __name__ == "__main__":
    unittest.main()
