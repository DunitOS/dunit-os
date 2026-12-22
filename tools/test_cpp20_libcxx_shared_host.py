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

    def audit(self, records, *, filesystem=False):
        self.manifest.write_text(json.dumps(records))
        return module.shared_objects(self.manifest, self.build, self.sysroot, filesystem=filesystem)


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


    def test_only_opt_in_mode_accepts_the_exact_filesystem_pic_sources(self):
        records = [self.record(f"filesystem/{Path(source).stem}")
                   for source in sorted(module.OPTIONAL_FILESYSTEM_SOURCES)]
        self.assertEqual(len(self.audit(self.records + records, filesystem=True)),
                         len(self.records) + len(records))
        with self.assertRaisesRegex(ValueError, "filesystem object inventory"):
            self.audit(self.records + records)
        with self.assertRaisesRegex(ValueError, "filesystem object inventory"):
            self.audit(self.records + records[:-1], filesystem=True)
        wrong = self.record(Path(records[0]["file"]).stem)
        with self.assertRaisesRegex(ValueError, "upstream PIC object"):
            self.audit(self.records + [wrong, *records[1:]], filesystem=True)

    def test_filesystem_symbols_must_be_real_exports_and_strong_cpp_imports(self):
        def listing(prefix):
            return "".join(prefix + module.FILESYSTEM_NAMESPACE + name + "path const&)\n"
                           for name in module.FILESYSTEM_FUNCTIONS)
        module.require_filesystem_symbols(listing("0000000a T "), defined=True)
        module.require_filesystem_symbols(listing("         U "), defined=False)
        for malformed in (listing(" w "), listing(" T "), " U rename\n",
                          listing(" U ").replace(module.FILESYSTEM_FUNCTIONS[0], "other(")):
            with self.subTest(malformed=malformed), self.assertRaisesRegex(ValueError, "strong native"):
                module.require_filesystem_symbols(malformed, defined=False)
        with self.assertRaisesRegex(ValueError, "strong native"):
            module.require_filesystem_symbols(listing("0000000a W "), defined=True)


if __name__ == "__main__":
    unittest.main()
