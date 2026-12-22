#!/usr/bin/env python3
"""Exercise the libunwind producer's source and target build gates."""

import json
from pathlib import Path
from runpy import run_path
import shlex
import tempfile
import unittest


RECIPE = run_path(str(Path(__file__).parent / "sdk/runtime/build_libunwind.py"))


class LibunwindRecipe(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory(prefix="dunit-libunwind-host-")
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.sysroot = self.root / "target sysroot"
        self.commands = self.root / "compile_commands.json"

    def write_commands(self, args, sources=("UnwindRegistersSave.S", "UnwindRegistersRestore.S")):
        self.commands.write_text(json.dumps([
            {"file": source, "command": shlex.join(args)}
            for source in sources
        ]))

    def test_rejects_non_release_source_before_unpacking(self):
        source = self.root / "malformed-source.tar.xz"
        source.write_bytes(b"not the pinned LLVM project tarball")
        with self.assertRaisesRegex(ValueError, "LLVM source SHA-256 mismatch"):
            RECIPE["extract_source"](source, self.root / "should-not-exist")
        self.assertFalse((self.root / "should-not-exist").exists())

    def test_rejects_missing_register_assembly(self):
        self.write_commands(["clang", "--target=x86_64-unknown-dunit",
                             f"--sysroot={self.sysroot}", "--no-default-config",
                             "-march=x86-64", "-nostdinc"], sources=("libunwind.cpp",))
        with self.assertRaisesRegex(ValueError, "omitted native register assembly"):
            RECIPE["audit_compiles"](self.commands, self.sysroot)

    def test_compile_audit_keeps_explicit_target_and_sysroot(self):
        for target in (["--target=x86_64-unknown-dunit"], ["-target", "x86_64-unknown-dunit"]):
            flags = [*target, f"--sysroot={self.sysroot}", "--no-default-config",
                     "-march=x86-64", "-nostdinc"]
            self.write_commands(["clang", *flags])
            self.assertEqual(RECIPE["audit_compiles"](self.commands, self.sysroot), 2)
            self.write_commands(["clang", *flags[:-1]])
            with self.assertRaisesRegex(ValueError, "invalid target compile command"):
                RECIPE["audit_compiles"](self.commands, self.sysroot)
        self.write_commands(["clang", "--target=x86_64-unknown-linux-gnu",
                             f"--sysroot={self.sysroot}", "--no-default-config",
                             "-march=x86-64", "-nostdinc"])
        with self.assertRaisesRegex(ValueError, "invalid target compile command"):
            RECIPE["audit_compiles"](self.commands, self.sysroot)


if __name__ == "__main__":
    unittest.main()
