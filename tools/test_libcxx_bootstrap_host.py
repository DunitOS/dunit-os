#!/usr/bin/env python3
"""Exercise the libc++ package provenance and target build gates."""

import hashlib
import json
from pathlib import Path
import shlex
import sys
import tempfile
import unittest


sys.path.insert(0, str(Path(__file__).resolve().parent / "sdk/runtime"))
import build_libcxx as recipe
ARCHIVE = Path("lib/libc++abi.a")


class LibcxxRecipe(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory(prefix="dunit-libcxx-host-")
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name)
        self.archive = self.root / ARCHIVE
        self.archive.parent.mkdir()
        self.archive.write_bytes(b"!<arch>\n")
        self.identity = {"target": "x86_64-unknown-dunit", "llvm_version": recipe.SOURCE_VERSION,
                         "source_sha256": recipe.SOURCE_SHA256,
                         "archive_sha256": hashlib.sha256(self.archive.read_bytes()).hexdigest(),
                         "unwind_sha256": "expected unwind"}

    def receipt(self, **changes):
        (self.root / "build.json").write_text(json.dumps({**self.identity, **changes}))

    def test_requires_matching_dependency_receipts_and_bytes(self):
        self.receipt()
        library, digest = recipe.load_package(self.root, ARCHIVE, unwind_sha256="expected unwind")
        self.assertEqual((library, digest), (self.archive, self.identity["archive_sha256"]))
        with self.assertRaisesRegex(ValueError, "runtime package identity mismatch"):
            recipe.load_package(self.root, ARCHIVE, unwind_sha256="different unwind")
        self.receipt(target="x86_64-unknown-linux-gnu")
        with self.assertRaisesRegex(ValueError, "runtime package identity mismatch"):
            recipe.load_package(self.root, ARCHIVE)
        self.receipt()
        self.archive.write_bytes(b"!<arch>\nchanged")
        with self.assertRaisesRegex(ValueError, "runtime package identity mismatch"):
            recipe.load_package(self.root, ARCHIVE)

    def test_rejects_escaping_receipt_even_if_valid(self):
        incoming = self.root / "incoming"
        (incoming / ARCHIVE).parent.mkdir(parents=True)
        (incoming / ARCHIVE).write_bytes(self.archive.read_bytes())
        self.receipt()
        (incoming / "build.json").symlink_to(self.root / "build.json")
        with self.assertRaisesRegex(ValueError, "runtime receipt escapes its package"):
            recipe.load_package(incoming, ARCHIVE, unwind_sha256="expected unwind")

    def test_producer_rejects_non_release_tar_before_unpacking(self):
        bogus = self.root / "bogus.tar.xz"
        bogus.write_bytes(b"not the pinned tarball")
        with self.assertRaisesRegex(ValueError, "LLVM source SHA-256 mismatch"):
            recipe.extract_source(bogus, self.root / "extract")
        self.assertFalse((self.root / "extract").exists())

    def test_filesystem_profile_requires_its_out_of_line_sources(self):
        sysroot = self.root / "target sysroot"
        manifest = self.root / "compile_commands.json"
        flags = ["clang++", "--target=x86_64-unknown-dunit", f"--sysroot={sysroot}",
                 "-nostdinc", "--no-default-config", "-march=x86-64"]
        core = ("string.cpp", "charconv.cpp", "vector.cpp", "algorithm.cpp")
        fs = ("directory_iterator.cpp", "operations.cpp", "path.cpp")

        def write_sources(sources):
            manifest.write_text(json.dumps([
                {"file": source, "output": f"cxx_static.dir/{source}.o",
                 "command": shlex.join(flags)} for source in sources
            ]))

        write_sources(core)
        self.assertEqual(recipe.audit_compiles(manifest, sysroot), len(core))
        with self.assertRaisesRegex(ValueError, "omitted required filesystem sources"):
            recipe.audit_compiles(manifest, sysroot, filesystem=True)
        write_sources(core + fs)
        self.assertEqual(recipe.audit_compiles(manifest, sysroot, filesystem=True), len(core + fs))

    def test_audit_requires_native_target_and_out_of_line_sources(self):
        sysroot = self.root / "target sysroot"
        manifest = self.root / "compile_commands.json"
        flags = ["clang++", "--target=x86_64-unknown-dunit", f"--sysroot={sysroot}",
                 "-nostdinc", "--no-default-config", "-march=x86-64"]
        entries = [{"file": source, "output": f"cxx_static.dir/{source}.o",
                    "command": shlex.join(flags)}
                   for source in ("string.cpp", "charconv.cpp", "vector.cpp", "algorithm.cpp")]
        manifest.write_text(json.dumps(entries))
        self.assertEqual(recipe.audit_compiles(manifest, sysroot), 4)
        manifest.write_text(json.dumps(entries[:-1]))
        with self.assertRaisesRegex(ValueError, "omitted required standard-library sources"):
            recipe.audit_compiles(manifest, sysroot)
        entries[-1]["command"] = shlex.join(flags[:-1])
        manifest.write_text(json.dumps(entries))
        with self.assertRaisesRegex(ValueError, "native target compile audit failed"):
            recipe.audit_compiles(manifest, sysroot)


if __name__ == "__main__":
    unittest.main()
