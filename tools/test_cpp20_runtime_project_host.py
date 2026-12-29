#!/usr/bin/env python3
"""Contract tests for the explicit Dunit C++20 runtime project driver."""

import contextlib
import hashlib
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

    def test_cmake_native_is_distinct_static_opt_in(self):
        ordinary = project.identity("static")
        selected = project.identity("static", cmake_static=True)
        self.assertEqual(ordinary["profile"], project.PROFILE)
        self.assertNotIn("cmake_abi_version", ordinary)
        self.assertEqual(selected["profile"], project.CMAKE_STATIC_PROFILE)
        self.assertEqual(selected["cmake_abi_version"], "3.31.6")
        self.assertEqual(selected["cmake_abi_source_sha256"], project.CMAKE_ABI_SOURCE_SHA256)
        with self.assertRaisesRegex(ValueError, "cannot use the dynamic runtime"):
            project.identity("dynamic", cmake_static=True)
        for flag in ("-std=c++17", "-std=gnu11", "-fPIC"):
            with self.subTest(flag=flag), self.assertRaises(ValueError):
                self.parse("-c", str(self.source), flag, mode="static")

    def test_cmake_native_language_and_pic_flags_are_compile_only(self):
        modules = self.root / "Modules"
        native = lambda *args, tool="cxx": project.parse_arguments(list(args), (self.root,), "static",
                                                                    cmake_modules=modules, tool=tool)
        result = native("-c", str(self.source), "-std=c++17", "-fPIC")
        self.assertEqual(result[1], ["-std=c++17", "-fPIC"])
        result = native("-c", str(self.source), "-std=gnu11", "-fPIC", tool="cc")
        self.assertEqual(result[1], ["-std=gnu11", "-fPIC"])
        result = native("-c", str(self.source), "-std=c++23")
        self.assertEqual(result[1], ["-std=c++23"])
        for flags, tool in ((("-std=gnu11",), "cxx"), (("-std=c++17",), "cc"),
                            (("-std=c++23",), "cc"), (("-std=c++26",), "cxx"),
                            (("-std=c++23", "-std=c++20"), "cxx"), (("-std=c++17", "-std=c++20"), "cxx"),
                            (("-fPIE",), "cxx"), (("-fpic",), "cxx"), (("-fno-pic",), "cxx"),
                            (("--sysroot=/usr",), "cxx"), (("-I/usr/include",), "cxx"),
                            (("-Xclang",), "cxx"), (("-march=native",), "cxx"), (("-fno-exceptions",), "cxx")):
            with self.subTest(flags=flags, tool=tool), self.assertRaises((ValueError, FileNotFoundError)):
                native("-c", str(self.source), *flags, tool=tool)
        for flags in (("-fPIC",), ("-std=c++17",), ("-std=c++23",), ("-pie",), ("-shared", "-Wl,-soname,libx.so.1")):
            with self.subTest(flags=flags), self.assertRaises(ValueError):
                native(str(self.source), *flags)

    def test_cpp23_static_explicit_and_compile_only(self):
        def parse(*args, tool="cxx", mode="static"):
            return project.parse_arguments(list(args), (self.root,), mode, tool=tool)
        self.assertEqual(parse("-c", str(self.source), "-std=c++23")[1], ["-std=c++23"])
        for args, tool, mode in [
            (("-c", str(self.source), "-std=c++23"), "cc", "static"),
            (("-c", str(self.source), "-std=c++23"), "cxx", "dynamic"),
            ((str(self.source), "-std=c++23"), "cxx", "static"),
            (("-c", str(self.source), "-std=c++20", "-std=c++23"), "cxx", "static"),
            (("-c", str(self.source), "-std=c++23", "-std=c17"), "cxx", "static"),
        ]:
            with self.subTest(args=args, tool=tool, mode=mode), self.assertRaises(ValueError):
                parse(*args, tool=tool, mode=mode)

    def test_cmake_exact_pinned_abi_source_is_only_external_input(self):
        inside = self.root / "source"
        inside.mkdir()
        modules = self.root / "Modules"
        modules.mkdir()
        for name in project.CMAKE_ABI_SOURCE_SHA256:
            (modules / name).write_text(f"fixture only: {name}\n")
        paths = {name: modules / name for name in project.CMAKE_ABI_SOURCE_SHA256}
        hashes = {name: hashlib.sha256(path.read_bytes()).hexdigest() for name, path in paths.items()}
        with patch.object(project, "CMAKE_ABI_SOURCE_SHA256", hashes):
            self.assertEqual(project.cmake_abi_inputs(modules), {name: p.read_bytes() for name,p in paths.items()})
            def native(*args, tool="cxx"):
                return project.parse_arguments(list(args), (inside,), "static", cmake_modules=modules, tool=tool)
            self.assertEqual(native("-c", str(paths["CMakeCXXCompilerABI.cpp"]))[0],
                             [paths["CMakeCXXCompilerABI.cpp"]])
            self.assertEqual(native("-c", str(paths["CMakeCCompilerABI.c"]), tool="cc")[0],
                             [paths["CMakeCCompilerABI.c"]])
            outside = self.root / "CMakeCXXCompilerABI.cpp"
            outside.write_bytes(paths["CMakeCXXCompilerABI.cpp"].read_bytes())
            for args in (("-c", str(outside)), ("-c", str(paths["CMakeCCompilerABI.c"])),
                         (str(paths["CMakeCXXCompilerABI.cpp"]),),
                         ("-c", str(paths["CMakeCXXCompilerABI.cpp"]), "-I", str(modules))):
                with self.subTest(args=args), self.assertRaises(ValueError):
                    native(*args)
            with self.assertRaises(ValueError):
                project.parse_arguments(["-c", str(paths["CMakeCXXCompilerABI.cpp"])], (inside,), "static")
            original = paths["CMakeCompilerABI.h"].read_bytes()
            paths["CMakeCompilerABI.h"].write_bytes(original+b"changed")
            with self.assertRaisesRegex(ValueError, "does not match pinned"):
                project.cmake_abi_inputs(modules)
            paths["CMakeCompilerABI.h"].unlink()
            alias = self.root / "alias.h"
            alias.write_bytes(original)
            paths["CMakeCompilerABI.h"].symlink_to(alias)
            with self.assertRaisesRegex(ValueError, "missing regular pinned"):
                project.cmake_abi_inputs(modules)

    def test_qtcore_opt_in_exact_compile_flags(self):
        modules = self.root / "Modules"
        def native(*args, tool="cxx"):
            return project.parse_arguments(list(args), (self.root,), "static", cmake_modules=modules, tool=tool)
        cxx_flags = ("-fvisibility=hidden", "-fvisibility-inlines-hidden", "-ffunction-sections",
                     "-fdata-sections", "-fexceptions", "-ftemplate-depth=2048")
        c_flags = ("-fvisibility=hidden", "-fno-exceptions", "-w",
                   "-ffunction-sections", "-fdata-sections", "-fexceptions")
        self.assertEqual(native("-c", str(self.source), *cxx_flags)[1], list(cxx_flags))
        self.assertEqual(native("-c", str(self.source), *c_flags, tool="cc")[1], list(c_flags))
        for flag in set(cxx_flags) | set(c_flags):
            with self.subTest(default=flag), self.assertRaises(ValueError):
                self.parse("-c", str(self.source), flag, mode="static")
        for flag in ("-fno-exceptions", "-fno-rtti", "-ftemplate-depth=4096", "-fvisibility=default", "-w"):
            with self.subTest(wrong=flag), self.assertRaises(ValueError):
                native("-c", str(self.source), flag)
        for flags, tool in ((cxx_flags, "cxx"), (c_flags, "cc")):
            for flag in flags:
                with self.subTest(link=flag, tool=tool), self.assertRaisesRegex(ValueError, "compile-only"):
                    native(str(self.source), flag, tool=tool)

    def test_cmake_moc_predefs_only_pinned_source_and_exact_includes(self):
        inside = self.root / "source"; inside.mkdir()
        modules = self.root / "Modules"; modules.mkdir()
        native_headers = self.root / "native-headers"; native_headers.mkdir()
        abi = modules / project.CMAKE_ABI_SOURCE["cxx"]
        abi.touch()
        args = ["-std=c++17", "-dM", "-E", "-c", str(abi), "-D__dunit__=1", "-I", str(native_headers)]
        flags, trace = project.cmake_native_predefs(args, (inside,), "static", modules, "cxx", (native_headers,))
        self.assertEqual(flags, ["-std=c++17", "-D__dunit__=1", "-I", native_headers])
        self.assertFalse(trace)
        for changed in (
            args + ["-o", "out"], args + ["-fPIC"], args + ["-MD"], args + ["-I", str(self.root)],
            args + ["-isystem", str(native_headers)], args + ["-dM"],
            args[:4] + [str(self.source)] + args[5:],
        ):
            with self.subTest(changed=changed), self.assertRaises((ValueError, FileNotFoundError)):
                project.cmake_native_predefs(changed, (inside,), "static", modules, "cxx", (native_headers,))
        with self.assertRaises(ValueError):
            project.cmake_native_predefs(args, (inside,), "static", modules, "cc", (native_headers,))
        with self.assertRaises(ValueError):
            project.cmake_native_predefs(args, (inside,), "static", modules, "cxx")
        with self.assertRaises(ValueError):
            project.parse_arguments(["-c", str(abi), "-I", str(native_headers)], (inside,), "static",
                                    cmake_modules=modules, tool="cxx")

    def test_profile_rejects_delimiter(self):
        for text in (";split", "'''", "@DIRNAME@", "line\nfeed"):
            with self.subTest(text=text), self.assertRaises(ValueError):
                project.relative(self.root / text, self.root)


if __name__ == "__main__":
    unittest.main()
