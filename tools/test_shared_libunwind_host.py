#!/usr/bin/env python3
"""Check the exact shared libunwind ELF policy and native object audit."""

import json
from pathlib import Path
import shlex
import sys
import tempfile
import unittest


sys.path.insert(0, str(Path(__file__).resolve().parent / "sdk/runtime"))
import build_shared_libunwind as recipe


DSO = """
  GNU_RELRO      ...
  GNU_EH_FRAME   ...
 0x0000000000000001 (NEEDED)             Shared library: [libc.so]
 0x000000000000000e (SONAME)             Library soname: [libunwind.so.1]
 0x000000000000001e (FLAGS)              BIND_NOW
"""


class SharedUnwindRecipe(unittest.TestCase):
    def test_exact_native_dso_contract(self):
        recipe.dynamic_contract(DSO, None, "libunwind.so.1", ("libc.so",))
        for value in (DSO.replace("libc.so", "libc.so.6"),
                      DSO.replace("libunwind.so.1", "libunwind.so"),
                      DSO + "[Requesting program interpreter: /host/ld.so]"):
            with self.subTest(value=value), self.assertRaisesRegex(ValueError, "unexpected native"):
                recipe.dynamic_contract(value, None, "libunwind.so.1", ("libc.so",))

    def test_preserves_dynamic_hardening_and_unwind_index(self):
        for value in (DSO.replace("GNU_RELRO", "NULL"),
                      DSO.replace("GNU_EH_FRAME", "NULL"),
                      DSO.replace("BIND_NOW", ""),
                      DSO + " (RUNPATH) [/host/lib]",
                      DSO + " (TEXTREL) 0",
                      DSO.replace("BIND_NOW", "TEXTREL BIND_NOW")):
            with self.subTest(value=value), self.assertRaisesRegex(ValueError, "expected indexed"):
                recipe.dynamic_contract(value, None, "libunwind.so.1", ("libc.so",))

    def test_audit_requires_pic_and_register_frames(self):
        with tempfile.TemporaryDirectory() as temporary:
            build = Path(temporary).resolve()
            manifest = build / "compile_commands.json"
            sysroot = build / "target sysroot"
            flags = ["clang", "-target", "x86_64-unknown-dunit",
                     f"--sysroot={sysroot}", "--no-default-config", "-nostdinc", "-march=x86-64", "-fPIC"]
            entries = [{"file": name, "output": f"unwind_shared_objects.dir/{name}.obj",
                        "command": shlex.join(flags)}
                       for name in sorted(recipe.REGISTER_OBJECTS)]
            manifest.write_text(json.dumps(entries))
            self.assertEqual(len(recipe.shared_objects(build, sysroot)), 2)
            manifest.write_text(json.dumps(entries[:-1]))
            with self.assertRaisesRegex(ValueError, "omitted native register assembly"):
                recipe.shared_objects(build, sysroot)
            entries[-1]["command"] = shlex.join(flags[:-1])
            manifest.write_text(json.dumps(entries))
            with self.assertRaisesRegex(ValueError, "invalid native PIC compile"):
                recipe.shared_objects(build, sysroot)


if __name__ == "__main__":
    unittest.main()
