#!/usr/bin/env python3
"""Check that the shared runtime metadata gate rejects host or wrong-profile inputs."""

from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent / "sdk/runtime"))
import build_libcxxabi_shared as module


CORE = """
  GNU_RELRO      0x020000  0x00020000
  GNU_EH_FRAME   0x000880  0x00000880
 0x000000000000001e (FLAGS) BIND_NOW
"""
CXXABI = CORE + """
 0x000000000000000e (SONAME) Library soname: [libc++abi.so.1]
 0x0000000000000001 (NEEDED) Shared library: [libunwind.so.1]
 0x0000000000000001 (NEEDED) Shared library: [libc.so]
"""
INTERP = f"""
  INTERP         0x000238  0x00000238
      [Requesting program interpreter: {module.sdk.INTERPRETER}]
"""


class SharedCxxAbiTests(unittest.TestCase):
    def test_shared_runtime_accepts_only_expected_soname_and_dependencies(self):
        def check(metadata):
            module.verify_dynamic_metadata(metadata, module.ABI_SONAME,
                                           [module.UNWIND_SONAME, module.LIBC], pie=False)
        check(CXXABI)
        for invalid in (
            CXXABI.replace("libc++abi.so.1", "libc++abi.so"),
            CXXABI.replace("libunwind.so.1", "libgcc_s.so.1"),
            CXXABI + INTERP,
            CXXABI + "  INTERP  0x000238\n",
        ):
            with self.subTest(invalid=invalid):
                with self.assertRaisesRegex(ValueError, "unexpected SONAME, dependencies or interpreter"):
                    check(invalid)

    def test_native_pie_requires_dunit_musl_and_has_no_soname(self):
        pie = CORE + INTERP + " 0x1 (NEEDED) Shared library: [libc.so]\n"
        module.verify_dynamic_metadata(pie, None, [module.LIBC], pie=True)
        for invalid in (pie.replace(module.sdk.INTERPRETER, "/lib64/ld-linux-x86-64.so.2"),
                        pie + " 0xe (SONAME) Library soname: [unexpected]\n",
                        pie.replace("  INTERP ", "  LOAD ")):
            with self.subTest(invalid=invalid):
                with self.assertRaisesRegex(ValueError, "unexpected SONAME, dependencies or interpreter"):
                    module.verify_dynamic_metadata(invalid, None, [module.LIBC], pie=True)

    def test_tls_wrapper_and_provider_require_strong_dynamic_symbols(self):
        defined = f"1: 0000000000000050 16 FUNC GLOBAL DEFAULT 9 {module.TLS_ENTRY}"
        imported = f"2: 0000000000000000 0 FUNC GLOBAL DEFAULT UND {module.TLS_PROVIDER}"
        symbols = defined + "\n" + imported
        self.assertTrue(module.strong_dynamic_function(symbols, module.TLS_ENTRY, defined=True))
        self.assertTrue(module.strong_dynamic_function(symbols, module.TLS_PROVIDER, defined=False))
        self.assertFalse(module.strong_dynamic_function("", module.TLS_ENTRY, defined=True))
        for bad in (imported.replace("GLOBAL", "WEAK"), imported.replace("DEFAULT", "HIDDEN"),
                    imported.replace("UND", "9"), imported + "\n" + imported):
            with self.subTest(bad=bad), self.assertRaisesRegex(ValueError, "unexpected dynamic TLS symbol"):
                module.strong_dynamic_function(bad, module.TLS_PROVIDER, defined=False)

    def test_runtime_requires_unwind_relro_now_without_search_path_or_textrel(self):
        for invalid in (
            CXXABI.replace("GNU_RELRO", "LOAD"),
            CXXABI.replace("GNU_EH_FRAME", "LOAD"),
            CXXABI.replace("BIND_NOW", ""),
            CXXABI + " 0x1d (RUNPATH) Library runpath: [/host/lib]\n",
            CXXABI + " 0xf (RPATH) Library rpath: [/host/lib]\n",
            CXXABI + " 0x16 (TEXTREL) 0x0\n",
            CXXABI.replace("BIND_NOW", "BIND_NOW TEXTREL"),
        ):
            with self.subTest(invalid=invalid):
                with self.assertRaisesRegex(ValueError, "needs RELRO, NOW and unwind headers"):
                    module.verify_dynamic_metadata(invalid, module.ABI_SONAME,
                                                   [module.UNWIND_SONAME, module.LIBC], pie=False)


if __name__ == "__main__":
    unittest.main()
