#!/usr/bin/env python3
"""Check header containment/profile and initialized TLS gates for the thread fixture."""

from pathlib import Path
import sys
import tempfile
import unittest


sys.path.insert(0, str(Path(__file__).resolve().parent / "sdk/runtime"))
import prepare_libcxx_threads as recipe


class LibcxxThreadsRecipe(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory(prefix="dunit-libcxx-threads-host-")
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name)
        self.package = self.root / "package"
        self.headers = self.package / "include/c++/v1"
        self.headers.mkdir(parents=True)
        self.config = self.headers / "__config_site"
        self.config.write_text("".join(f"#define {macro} 1\n" for macro in (
            "_LIBCPP_HAS_THREADS", "_LIBCPP_HAS_THREAD_API_PTHREAD", "_LIBCPP_HAS_MUSL_LIBC")))

    def test_requires_native_threaded_musl_headers(self):
        self.assertEqual(recipe.validated_headers(self.package), self.headers)
        self.config.write_text(self.config.read_text().replace("_LIBCPP_HAS_THREADS 1", "_LIBCPP_HAS_THREADS 0"))
        with self.assertRaisesRegex(ValueError, "native threaded musl profile"):
            recipe.validated_headers(self.package)

    def test_rejects_header_symlink_outside_package(self):
        outside = self.root / "outside-thread-header"
        outside.write_text("/* not part of this package */\n")
        (self.headers / "thread").symlink_to(outside)
        with self.assertRaisesRegex(ValueError, "unsupported libc[+][+] header symlink"):
            recipe.validated_headers(self.package)

    def test_requires_one_initialized_tls_segment(self):
        valid = "  TLS  0x054000 0x254000 0x254000 0x4 0x18 R 0x8\n"
        recipe.require_initialized_tls(valid)
        for malformed in ("", valid + valid, valid.replace("0x4 0x18", "0x0 0x18"),
                          valid.replace("0x4 0x18", "0x20 0x18")):
            with self.subTest(malformed=malformed), self.assertRaisesRegex(ValueError, "initialized native PT_TLS"):
                recipe.require_initialized_tls(malformed)


if __name__ == "__main__":
    unittest.main()
