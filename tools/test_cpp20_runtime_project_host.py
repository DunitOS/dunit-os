#!/usr/bin/env python3
"""Contract tests for the explicit Dunit C++20 runtime project driver."""

import contextlib
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent / "sdk"))
import dunit_cxx_runtime_project as project
import dunit_cxx_runtime_shared as shared


class ProjectTests(unittest.TestCase):
    def setUp(self):
        fixture = tempfile.TemporaryDirectory()
        self.addCleanup(fixture.cleanup)
        self.root = Path(fixture.name)
        self.source = self.root / "source.cpp"
        self.source.touch()
        self.dso = self.root / "libsample.so.1"
        self.dso.touch()

    def parse(self, *args, mode="dynamic"):
        return project.parse_arguments(list(args), (self.root,), mode)

    def test_exact_native_header_order_and_language(self):
        sysroot, resource, headers = (self.root / p for p in ("sysroot", "resource", "libcxx"))
        cxx = project.compile_command("clang++", sysroot, resource, headers, "dynamic", "cxx", True)
        cc = project.compile_command("clang++", sysroot, resource, headers, "static", "cc", False)
        self.assertIn("-fPIC", cxx)
        self.assertIn("-fexceptions", cxx)
        self.assertIn("-frtti", cxx)
        self.assertIn("-std=c++20", cxx)
        self.assertIn("-fno-pic", cc)
        self.assertIn("-std=c17", cc)
        self.assertNotIn(headers, cc)
        for args in (cc, cxx):
            self.assertIn("--no-default-config", args)
            self.assertIn("-nostdinc", args)
            self.assertIn("--target=x86_64-unknown-dunit", args)
            self.assertLess(args.index(sysroot / "include"), args.index(resource))
        self.assertLess(cxx.index(headers), cxx.index(sysroot / "include"))

    def test_host_search_and_policy_overrides_rejected(self):
        for arg in ("-L/usr/lib", "-lstdc++", "-Wl,-rpath,/usr/lib",
                    "-Wl,--allow-shlib-undefined", "-Wl,--dynamic-linker=/x",
                    "-fno-exceptions", "-fno-rtti", "-isystem", "-Xclang",
                    "--sysroot=/usr", "-I/usr/include", "@flags"):
            with self.subTest(arg=arg), self.assertRaises((ValueError, FileNotFoundError)):
                self.parse("-c", str(self.source), arg)

    def test_soname_allowed_only_for_shared_non_runtime_library(self):
        self.assertEqual(self.parse(str(self.dso), "-shared", "-Wl,-soname,libnew.so.1")[7], "libnew.so.1")
        for args, mode in ((("-shared",), "dynamic"),
                           (("-shared", "-Wl,-soname,libnew.so.1"), "static"),
                           (("-shared", "-Wl,-soname,libc++.so.1"), "dynamic"),
                           (("-Wl,-soname,libnew.so.1",), "dynamic")):
            with self.subTest(args=args, mode=mode), self.assertRaises(ValueError):
                self.parse(str(self.dso), *args, mode=mode)

    def test_only_meson_same_directory_build_rpath_is_removed(self):
        with contextlib.chdir(self.root):
            result = self.parse(str(self.dso), "-Wl,-rpath,$ORIGIN/")
            self.assertEqual(result[3], [])
            for args in (("-c", str(self.source)), (str(self.source),),
                         (str(self.dso), "-shared", "-Wl,-soname,libnew.so.1")):
                with self.subTest(args=args), self.assertRaisesRegex(ValueError, "RUNPATH"):
                    self.parse(*args, "-Wl,-rpath,$ORIGIN/")

    def test_shared_elf_gates_exact_dependency_and_wx(self):
        good = """  LOAD 0x0 0x0 0x0 0x1 0x1 R E 0x1000
  GNU_STACK 0x0 0x0 0x0 0x0 0x0 RW 0x10
  GNU_RELRO
  GNU_EH_FRAME
  (SONAME) Library soname: [libsample.so.1]
  (NEEDED) Shared library: [libc.so]
  (FLAGS) BIND_NOW
"""
        options = {"pie": False, "soname": ("libsample.so.1",), "dependencies": ("libc.so",)}
        with patch.object(shared.bootstrap, "require_profile_image"), patch.object(
            shared.subprocess, "check_output", return_value=good
        ) as read:
            self.assertEqual(shared.image_metadata(self.dso, **options), (["libsample.so.1"], ["libc.so"]))
            self.assertEqual(read.call_args.kwargs["env"]["LC_ALL"], "C")
            for bad in (good.replace("R E", "RWE"), good.replace("RW 0x10", "RWE 0x10"),
                        good + "(RUNPATH) Library runpath: [$ORIGIN]", good + "(TEXTREL) 0x0",
                        good.replace("libc.so", "libstdc++.so.6"), good.replace("BIND_NOW", ""),
                        good + "  INTERP\n"):
                read.return_value = bad
                with self.subTest(bad=bad), self.assertRaises(ValueError):
                    shared.image_metadata(self.dso, **options)

    def test_launcher_uses_only_the_relocated_sdk(self):
        kit = self.root / "kit"
        sdk = kit / "Dunit SDK/tools/sdk"
        profiles = kit / "profiles"
        profiles.mkdir(parents=True)
        sdk.mkdir(parents=True)
        launcher = profiles / "dunit-runtime-cxx"
        launcher.write_text(project.launcher_source("../Dunit SDK/tools/sdk", "cxx"))
        launcher.chmod(0o755)
        for name in project.SDK_MODULES:
            (sdk / name).write_text("# Trusted SDK test companion.\n")
        (sdk / project.SDK_MODULES[0]).write_text(
            "import sys\n"
            "def driver(profile, tool, args):\n"
            "    print(tool, profile.name, *args, sys.flags.isolated, sys.flags.no_site)\n"
        )
        ambient = self.root / "ambient"
        ambient.mkdir()
        # Inert look-alikes: none is a valid SDK module or performs an action.
        for name in project.SDK_MODULES:
            (ambient / name).write_text("# Ambient non-SDK file.\n")
        env = {**os.environ, "PYTHONPATH": str(ambient)}
        moved = kit.with_name("relocated kit")
        kit.rename(moved)
        launcher = moved / launcher.relative_to(kit)
        result = subprocess.run([launcher, "--version"], env=env, text=True, capture_output=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout.strip(), "cxx runtime.json --version 1 1")
        companion = moved / sdk.relative_to(kit) / project.SDK_MODULES[1]
        companion.unlink()
        result = subprocess.run([launcher, "--version"], env=env, text=True, capture_output=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("selected SDK is unavailable", result.stderr)
        self.assertIn(project.SDK_MODULES[1], result.stderr)
        self.assertEqual(result.stdout, "")
        (moved / "Dunit SDK").rename(moved / "SDK not at expected path")
        result = subprocess.run([launcher, "--version"], env=env, text=True, capture_output=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("selected SDK is unavailable", result.stderr)
        self.assertEqual(result.stdout, "")

    def test_profile_rejects_delimiter(self):
        for text in (";split", "'''", "@DIRNAME@", "line\nfeed"):
            with self.subTest(text=text), self.assertRaises(ValueError):
                project.relative(self.root / text, self.root)


if __name__ == "__main__":
    unittest.main()
