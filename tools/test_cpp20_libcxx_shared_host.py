#!/usr/bin/env python3
"""Check that the shared STL recipe selects and audits only the upstream PIC target."""

import json
from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent / "sdk/runtime"))
import build_libcxx_shared as module


class SharedObjectsTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.build = self.root / "build"
        self.build.mkdir()
        self.sysroot = self.root / "sysroot"
        self.manifest = self.build / "compile_commands.json"
        self.prefix = Path("libcxx/src/CMakeFiles/cxx_shared.dir")
        self.records = [self.record(name) for name in ("string", "charconv", "vector", "algorithm")]

    def record(self, name):
        source = f"{name}.cpp"
        output = self.prefix / f"{source}.o"
        return {"file": source, "output": str(output), "command": (
            f"clang++ --target={module.sdk.TARGET} --sysroot={self.sysroot} --no-default-config "
            f"-fPIC -nostdinc -march=x86-64 -isystem {self.sysroot}/include -o {output} -c {source}"
        )}

    def audit(self, records):
        self.manifest.write_text(json.dumps(records))
        return module.shared_objects(self.manifest, self.build, self.sysroot)


    def test_shared_library_needed_entry_does_not_replace_actual_imports(self):
        conversion = "U std::__1::to_chars(char*, char*, double, std::__1::chars_format, int)\n"
        string = "U std::__1::basic_string<char, Traits, Allocator>::append(char const*, unsigned long)\n"
        module.require_bridge_imports(conversion + string)
        for missing in (conversion, string):
            with self.assertRaisesRegex(ValueError, "must import shared floating charconv and string append"):
                module.require_bridge_imports(missing)

    def test_selects_shared_objects_and_ignores_static_objects(self):
        absolute = {**self.records[0], "output": str(self.build / self.records[0]["output"])}
        static = {**self.records[0], "output": "libcxx/src/CMakeFiles/cxx_static.dir/string.cpp.o"}
        selected = self.audit([absolute, *self.records[1:], static])
        self.assertEqual(selected, [self.build / record["output"] for record in self.records])

    def test_rejects_non_pic_or_host_compiles(self):
        for drop in (("-fPIC", ""), ("--no-default-config", ""), (f"--sysroot={self.sysroot}", "--sysroot=/host"),
                     (f"-isystem {self.sysroot}/include", "-isystem /host/include")):
            with self.subTest(drop=drop):
                broken = {**self.records[0], "command": self.records[0]["command"].replace(*drop)}
                with self.assertRaisesRegex(ValueError, "not an isolated native PIC object"):
                    self.audit([broken, *self.records[1:]])

    def test_rejects_incomplete_duplicate_or_escaping_objects(self):
        outside = {**self.records[0], "output": str(self.prefix / "../escaped.o")}
        with self.assertRaisesRegex(ValueError, "not an isolated native PIC object"):
            self.audit([outside, *self.records[1:]])
        for records in (self.records[:-1], [*self.records, self.records[0]]):
            with self.assertRaisesRegex(ValueError, "inventory is incomplete or ambiguous"):
                self.audit(records)


if __name__ == "__main__":
    unittest.main()
