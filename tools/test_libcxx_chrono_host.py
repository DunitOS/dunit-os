#!/usr/bin/env python3
"""Check that the chrono smoke requires the pinned libc++ and native musl members."""

from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent / "sdk/runtime"))
from prepare_libcxx_chrono import chrono_headers
from static_libcxx_smoke import require_link_members


class LibcxxChronoRecipe(unittest.TestCase):
    def test_requires_musl_and_monotonic_clock_configuration(self):
        with tempfile.TemporaryDirectory() as temporary:
            package = Path(temporary).resolve()
            headers = package / "include/c++/v1"
            headers.mkdir(parents=True)
            config = headers / "__config_site"
            musl = "#define _LIBCPP_HAS_MUSL_LIBC 1\n"
            clock = "#define _LIBCPP_HAS_MONOTONIC_CLOCK 1\n"
            config.write_text(musl + clock)
            self.assertEqual(chrono_headers(package), headers)
            for incomplete in (musl, clock):
                with self.subTest(incomplete=incomplete):
                    config.write_text(incomplete)
                    with self.assertRaisesRegex(ValueError, "native musl clock profile"):
                        chrono_headers(package)

    def test_requires_exact_archive_members(self):
        library = Path("/verified runtime/lib/libc++.a")
        valid = f"{library}(chrono.cpp.obj)\nlibc.a(clock_gettime.lo)\nlibc.a(clock_nanosleep.lo)\n"

        def verify(linked):
            require_link_members(linked, library, ("chrono.cpp",), ("clock_gettime", "clock_nanosleep"))

        verify(valid)
        for wrong in (valid.replace(str(library), "/host/libc++.a"),
                      valid.replace(str(library), "/unrelated" + str(library)),
                      valid.replace("chrono.cpp.obj", "not_chrono.cpp.obj"),
                      valid.replace("libc.a(clock_gettime.lo)", "/host/libc.a(clock_gettime.lo)"),
                      valid.replace("libc.a(clock_nanosleep.lo)", "")):
            with self.subTest(wrong=wrong):
                with self.assertRaisesRegex(ValueError, "fixture did not select"):
                    verify(wrong)


if __name__ == "__main__":
    unittest.main()
