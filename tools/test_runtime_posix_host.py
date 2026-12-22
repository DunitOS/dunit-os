#!/usr/bin/env python3
"""Check the mixed-runtime fixture's frame logic and SDK binding on the host."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent / "sdk/runtime"))
from prepare_runtime_posix import FIXTURE, static_profile


class RuntimePosixHostTests(unittest.TestCase):
    def test_frame_codec_rejects_bad_payloads_and_wrong_correlation(self):
        with tempfile.TemporaryDirectory() as temp:
            exe = Path(temp) / "frame-check"
            subprocess.run(["c++", "-std=c++20", "-Wall", "-Wextra", "-Werror",
                            FIXTURE / "frame_host.cpp", "-o", exe], check=True)
            subprocess.run([exe], check=True)

    def test_static_profile_must_bind_the_selected_sdk_sysroot(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp).resolve()
            native = root / "SDK/sysroot"
            other = root / "another SDK/sysroot"
            native.mkdir(parents=True)
            other.mkdir(parents=True)
            profile = root / "profile.json"
            profile.write_text(json.dumps({"sysroot": "SDK/sysroot"}))
            self.assertEqual(len(static_profile(profile, native)), 64)
            for wrong in ("another SDK/sysroot", str(native), "", [], None):
                with self.subTest(wrong=wrong):
                    profile.write_text(json.dumps({"sysroot": wrong}))
                    with self.assertRaisesRegex(ValueError, "selected SDK"):
                        static_profile(profile, native)


if __name__ == "__main__":
    unittest.main()
