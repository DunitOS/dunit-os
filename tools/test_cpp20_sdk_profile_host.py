#!/usr/bin/env python3
"""Run the real SDK CLI and external Make project with fake compiler tools.

The fake tools record argv and emit only ELF metadata/archive magic; they do
not produce runnable programs. Native link and guest acceptance are separate.
"""
import hashlib
import json
import os
from pathlib import Path
import shutil
from runpy import run_path
import stat
import struct
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
DRIVER = run_path(str(ROOT / "tools/sdk/dunit_cxx.py"))
INTERPRETER, LLVM_VERSION, SEARCH_ENV, TARGET = (
    DRIVER[name] for name in ("INTERPRETER", "LLVM_VERSION", "SEARCH_ENV", "TARGET")
)
PROJECT = ROOT / "tests/fixtures/cpp20-sdk-project"
FAKE = f"#!{sys.executable}\n" + '''
import json
import os
from pathlib import Path
import struct
import sys

program = Path(sys.argv[0]).name
args = sys.argv[1:]
with open(os.environ["CPP20_TOOL_RECORD"], "a") as log:
    print(json.dumps({"program": program, "args": args, "cwd": os.getcwd(),
                      "search": [key for key in os.environ if key in "SEARCH_ENV_FIXTURE"]}), file=log)
if args == ["--version"] or (program == "ld.lld" and args == ["-v"]):
    label = "clang version" if program == "clang++" else "LLD"
    override = "CPP20_CLANG_VERSION" if program == "clang++" else "CPP20_LLD_VERSION"
    version = os.environ.get(override, "LLVM_VERSION_FIXTURE")
    print(f"{label} {version} (normal release banner)")
    sys.exit(0)
if program == "clang++" and "-E" in args:
    assert "-nostdinc" in args
    if "-dM" in args:
        print("#define __cplusplus 202002L")
    if "-v" in args:
        print("#include <...> search starts here:", args[args.index("-isystem") + 1], file=sys.stderr)
    sys.exit(0)
if program == "ld.lld" and os.environ.get("CPP20_FAIL_LINK"):
    sys.exit(37)
if program == "x86_64-dunit-ar":
    assert args[0] in ("rcs", "csrD")
    assert all(Path(path).is_file() for path in args[2:])
    Path(args[1]).write_bytes(b"!<arch>\\n")
    sys.exit(0)
kind = 3 if "-pie" in args else 2 if program == "ld.lld" else 1
elf = bytearray(64)
elf[:7] = b"\\x7fELF\\x02\\x01\\x01"
struct.pack_into("<HH", elf, 16, kind, 62)
if program == "ld.lld":
    base = 0 if kind == 3 else 0x200000
    count = 8 if kind == 3 else 5
    phoff, phsize = 64, 56
    table_size = count * phsize
    shape = os.environ.get("CPP20_LINK_SHAPE")
    # Match the actual failed LLD table shape (8 entries, reserved for 9)
    # without building or running executable code in these pure tests.
    declared_size = table_size + phsize if shape == "oversized-phdr" else table_size
    declared_vaddr = phoff + 8 if shape == "wrong-phdr-address" else phoff
    mapped = shape not in ("unmapped-table", "static-unmapped-table")
    first_type = 0 if shape in ("unmapped-table", "static-unmapped-table", "no-phdr") else 6
    def ph(typ, flags, offset, vaddr, filesz, memsz, align):
        return struct.pack("<IIQQQQQQ", typ, flags, offset, base + vaddr, base + vaddr,
                           filesz, memsz, align)
    declared = ph(first_type, 4, phoff, declared_vaddr, declared_size, declared_size, 8)
    interp = None
    phdrs = [declared]
    if kind == 3:
        interp = args[args.index("--dynamic-linker") + 1].encode() + bytes(1)
        phdrs.append(ph(3, 4, 0x238, 0x238, len(interp), len(interp), 1))
    phdrs += [ph(1, 4, 0, 0, 0x300 if mapped else 0x100,
                0x100 if shape == "short-load-memsz" else 0x300, 0x1000),
              ph(1, 5, 0x1000, 0x1000, 0x40, 0x40, 0x1000),
              ph(1, 6, 0x2000, 0x2000, 0x100, 0x1000, 0x1000)]
    if kind == 3:
        phdrs += [ph(2, 6, 0x2000, 0x2000, 0x40, 0x40, 8),
                  declared if shape == "duplicate-phdr" else
                  ph(0x6474e552, 4, 0x2000, 0x2000, 0x100, 0x1000, 1)]
    phdrs.append(ph(0x6474e551, 6, 0, 0, 0, 0, 0))
    assert len(phdrs) == count
    elf.extend(bytes(0x2100 - len(elf)))
    struct.pack_into("<IQQQIHHH", elf, 20, 1, base + 0x1000, phoff, 0, 0, 64, phsize,
                     257 if shape == "too-many-phdrs" else count)
    elf[phoff:phoff + table_size] = b"".join(phdrs)
    if interp:
        elf[0x238:0x238 + len(interp)] = interp
    if shape == "out-of-file-table":
        del elf[phoff + table_size - 1:]
Path(args[args.index("-o") + 1]).write_bytes(elf)
'''.replace('"SEARCH_ENV_FIXTURE"', repr(SEARCH_ENV)).replace('LLVM_VERSION_FIXTURE', LLVM_VERSION)


def elf(kind):
    data = bytearray(64)
    data[:7] = b"\x7fELF\x02\x01\x01"
    struct.pack_into("<HH", data, 16, kind, 62)
    return data


class CppSdkProfile(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(prefix="dunit-cpp20-profile-host-")
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.kit = self.root / "producer toolkit"
        self.sdk = self.kit / "installed SDK"
        self.llvm = self.root / "external LLVM bin"
        self.project = self.root / "external app"
        self.record = self.root / "tool-record.jsonl"
        shutil.copytree(PROJECT, self.project)
        shutil.copytree(ROOT / "tools/sdk/templates", self.sdk / "tools/sdk/templates")
        for path in ("tools/dunit_sdk.py", "tools/sdk/dunit_cxx.py", "tools/sdk/bundle.py"):
            shutil.copyfile(ROOT / path, self.sdk / path)
        self.put(self.sdk / "sdk-layout.json", b"{}")
        self.put(self.sdk / "licenses/musl-COPYRIGHT", b"test fixture only")
        for name in ("include/stdio.h", "include/string.h", "include/dunit/syscall.h"):
            self.put(self.sysroot / name, b"/* fixture */\n")
        for name in ("crt1.o", "Scrt1.o", "crti.o", "crtn.o"):
            self.put(self.sysroot / "lib" / name, elf(1))
        self.put(self.sysroot / "lib/libc.a", b"!<arch>\n")
        self.put(self.sysroot / "lib/libc.so", elf(3))
        self.put(self.sysroot / "lib" / Path(INTERPRETER).name, elf(3))
        for name in ("x86_64-dunit-ar", "x86_64-dunit-cc", "x86_64-dunit-strip"):
            self.tool(self.sysroot / "bin" / name)
        for name in ("clang++", "ld.lld"):
            self.tool(self.llvm / name)
        self.env = os.environ.copy()
        for key in SEARCH_ENV:
            self.env[key] = str(self.root / "unused host search")
        extra_python = self.root / "unrelated Python package"
        self.put(extra_python / "sdk/__init__.py", b"raise AssertionError('not the Dunit SDK')\n")
        self.env.update(CPP20_TOOL_RECORD=str(self.record), PYTHONDONTWRITEBYTECODE="1",
                        PYTHONPATH=str(extra_python))

    @property
    def sysroot(self):
        return self.sdk / "sysroot"

    @property
    def profiles(self):
        return self.kit / "writable C++ profiles"

    @staticmethod
    def put(path, data):
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)

    def tool(self, path):
        self.put(path, FAKE.encode())
        path.chmod(0o755)

    def run_command(self, command, *, status=0, contains=None, extra_env=None):
        result = subprocess.run(command, cwd=self.project, env={**self.env, **(extra_env or {})},
                                capture_output=True, text=True, timeout=30)
        combined = result.stdout + result.stderr
        self.assertEqual(result.returncode, status, combined)
        if contains:
            self.assertIn(contains, combined)
        return combined

    def generate(self, mode=None, *, output=None, **options):
        command = [sys.executable, self.sdk / "tools/dunit_sdk.py", "--sysroot", self.sysroot,
                   "--output", output if output is not None else self.profiles]
        if mode:
            command += ["--cxx-bootstrap", mode]
        return self.run_command(command, **options)

    def profile(self, mode):
        return self.profiles / f"cxx-bootstrap-{mode}.json"

    def consumer(self, mode, *args, **options):
        command = [sys.executable, self.sdk / "tools/sdk/dunit_cxx.py", "--profile", self.profile(mode),
                   "--llvm-bin", self.llvm, *args]
        return self.run_command(command, **options)

    def events(self):
        return [json.loads(line) for line in self.record.read_text().splitlines()] if self.record.exists() else []

    def sdk_dirs(self):
        return [self.sdk, *[path for path in self.sdk.rglob("*") if path.is_dir()]]

    def writable_sdk_dirs(self):
        for path in self.sdk_dirs():
            path.chmod(0o755)

    def seal_bundle(self):
        files = {path.relative_to(self.sdk).as_posix(): {
            "sha256": hashlib.sha256(path.read_bytes()).hexdigest(),
            "size": path.stat().st_size, "mode": stat.S_IMODE(path.stat().st_mode),
        } for path in self.sdk.rglob("*") if path.is_file()}
        (self.sdk / "sdk-manifest.json").write_text(json.dumps({"schema_version": 1, "files": files}))

    def verify_bundle(self):
        return self.run_command([sys.executable, self.sdk / "tools/sdk/bundle.py", "verify", self.sdk],
                                contains="SDK files")

    def make(self, mode, *targets):
        return self.run_command(["make", f"PYTHON={sys.executable}", f"SDK={self.sdk}",
                                 f"CXX_PROFILE_DIR={self.profiles}", f"LLVM_BIN={self.llvm}",
                                 f"MODE={mode}", *targets])

    def assert_link_metadata(self, path, kind):
        data = path.read_bytes()
        self.assertEqual(len(data), 0x2100)
        self.assertEqual(data[:20], elf(kind)[:20])
        self.assertEqual(struct.unpack_from("<HHH", data, 52), (64, 56, 8 if kind == 3 else 5))

    def test_external_make_after_relocation_keeps_target_inputs(self):
        original = self.kit
        self.seal_bundle()
        verified = self.verify_bundle()
        self.addCleanup(self.writable_sdk_dirs)
        for path in self.sdk_dirs():
            path.chmod(0o555)
        forbidden = self.sdk / "cxx-profiles"
        self.generate("static", output=forbidden, status=2, contains="outside the sysroot and sealed SDK")
        self.assertFalse(forbidden.exists())
        for mode in ("static", "pie"):
            self.generate(mode)
            payload = self.profile(mode).read_text()
            self.assertNotIn(str(original), payload)
            self.assertNotIn(str(self.llvm), payload)
            self.assertEqual(json.loads(payload)["sysroot"], "../installed SDK/sysroot")
        self.assertEqual(self.verify_bundle(), verified)
        self.kit = self.root / "different relocated toolkit with spaces"
        original.rename(self.kit)
        self.sdk = self.kit / "installed SDK"
        self.assertFalse(original.exists())
        self.assertEqual(self.verify_bundle(), verified)
        for mode, kind in (("static", 2), ("pie", 3)):
            with self.subTest(mode=mode):
                before = len(self.events())
                self.make(mode)
                operations = self.events()[before:]
                commands = [event for event in operations if event["args"] != ["--version"]]
                self.assertEqual([event["program"] for event in commands], [
                    "clang++", "clang++", "x86_64-dunit-cc", "x86_64-dunit-ar", "ld.lld"])
                clang = commands[:2]
                lld = commands[-1]
                for event in operations:
                    if event["program"] in ("clang++", "ld.lld"):
                        self.assertEqual(event["search"], [])
                for event in clang:
                    for flag in (f"--target={TARGET}", f"--sysroot={self.sysroot}", "--no-default-config",
                                 "-nostdinc", str(self.sysroot / "include"), "-fno-exceptions", "-fno-rtti",
                                 "-fPIE" if mode == "pie" else "-fno-pic", "-c", "-v"):
                        self.assertIn(flag, event["args"])
                self.assertEqual(lld["cwd"], str(self.sysroot / "lib"))
                flags = ["-m", "elf_x86_64", f"--sysroot={self.sysroot}", "--fatal-warnings",
                         "--no-undefined", "-z", "separate-loadable-segments", "-z", "noexecstack",
                         "-z", "relro", "-z", "now"]
                flags += ["-pie", "--dynamic-linker", INTERPRETER] if kind == 3 else ["-static"]
                self.assertEqual(lld["args"][:len(flags) + 1], flags + ["--trace"])
                self.assertEqual(lld["args"][-6:], ["Scrt1.o" if kind == 3 else "crt1.o", "crti.o",
                    str(self.project / "build" / mode / "main.o"),
                    str(self.project / "build" / mode / "libproject.a"),
                    "libc.so" if kind == 3 else "libc.a", "crtn.o"])
                self.assertIn("--trace", lld["args"])
                if mode == "pie":
                    self.assertIn(INTERPRETER, lld["args"])
                    self.assertNotIn("-static", lld["args"])
                else:
                    self.assertNotIn("--dynamic-linker", lld["args"])
                    self.assertIn("-static", lld["args"])
                self.assert_link_metadata(self.project / "build" / mode / "cpp20_sdk", kind)
        self.assertNotIn(str(original), self.record.read_text())
        self.assertEqual(self.verify_bundle(), verified)
        self.make("static", "clean")
        self.assertFalse((self.project / "build/static/cpp20_sdk").exists())
        self.assertTrue((self.project / "build/pie/cpp20_sdk").exists())
        before = len(self.events())
        self.make("static")
        self.assertGreater(len(self.events()), before)
        self.assertTrue((self.project / "build/static/cpp20_sdk").exists())
        self.assertEqual(self.verify_bundle(), verified)

    def cmake_profiles(self, mode):
        self.run_command([sys.executable, self.sdk / "tools/dunit_sdk.py",
                          "--sysroot", self.sysroot, "--output", self.profiles,
                          "--cxx-cmake", mode], contains=f"generated toolchain-cxx-{mode}.cmake")

    def test_cmake_compiler_wrappers_after_relocation(self):
        original = self.kit
        self.seal_bundle()
        verified = self.verify_bundle()
        for mode in ("static", "pie"):
            self.cmake_profiles(mode)
        self.kit = self.root / "relocated SDK and cross files"
        original.rename(self.kit)
        self.sdk = self.kit / "installed SDK"
        env = {"DUNIT_LLVM_BIN": str(self.llvm)}
        for mode, kind in (("static", 2), ("pie", 3)):
            with self.subTest(mode=mode):
                cc = self.profiles / f"dunit-cc-{mode}"
                cxx = self.profiles / f"dunit-cxx-{mode}"
                cross = (self.profiles / f"toolchain-cxx-{mode}.cmake").read_text()
                self.assertIn(cxx.name, cross)
                self.assertIn(cc.name, cross)
                self.assertNotIn(str(original), cross)
                self.run_command([cc, "-c", "bridge.c", "-o", "bridge.c.obj"], extra_env=env)
                c = self.events()[-1]
                self.assertEqual(c["program"], "x86_64-dunit-cc")
                self.assertEqual("-dynamic" in c["args"], mode == "pie")
                self.run_command([cxx, f"--target={TARGET}", "-O3", "-DNDEBUG", "-MD",
                                  "-MT", "main.cpp.obj", "-MF", "main.cpp.obj.d",
                                  "-c", "main.cpp", "-o", "main.cpp.obj"], extra_env=env)
                compiler = self.events()[-1]
                self.assertEqual(compiler["program"], "clang++")
                self.assertEqual(compiler["search"], [])
                for flag in (f"--sysroot={self.sysroot}", "-O3", "-DNDEBUG", "-MD",
                             "-fPIE" if mode == "pie" else "-fno-pic"):
                    self.assertIn(flag, compiler["args"])
                self.run_command([cxx, "-O3", "-DNDEBUG", "-Wall", "main.cpp.obj",
                                  "bridge.c.obj", "-o", "fixture"], extra_env=env)
                linker = self.events()[-1]
                self.assertEqual(linker["program"], "ld.lld")
                self.assertEqual(linker["cwd"], str(self.sysroot / "lib"))
                self.assertNotIn("-O3", linker["args"])
                self.assert_link_metadata(self.project / "fixture", kind)
        self.assertNotIn(str(original), self.record.read_text())
        self.assertEqual(self.verify_bundle(), verified)

    def test_cmake_wrapper_refuses_unsupported_options(self):
        self.cmake_profiles("static")
        cxx = self.profiles / "dunit-cxx-static"
        self.put(self.project / "existing.obj", b"unchanged")
        env = {"DUNIT_LLVM_BIN": str(self.llvm)}
        for option in ("--target=x86_64-unknown-linux-gnu", "--sysroot=/usr", "-I/usr/include",
                       "-std=c++23", "-shared", "@flags"):
            with self.subTest(option=option):
                self.run_command([cxx, option, "-c", "main.cpp", "-o", "existing.obj"],
                                 extra_env=env, status=1, contains="unsupported project bootstrap argument")
        self.run_command([cxx, "-MD", "-MF", "main.cpp", "-c", "main.cpp", "-o", "existing.obj"],
                         extra_env=env, status=1, contains="dependency output aliases")
        self.run_command([cxx, "-MD", "-MF", "-c", "main.cpp", "-o", "existing.obj"],
                         extra_env=env, status=1, contains="requires an explicit dependency path")
        self.assertEqual((self.project / "existing.obj").read_bytes(), b"unchanged")
        self.assertEqual(self.events(), [])

    def test_meson_cross_files_and_native_tool_arguments(self):
        original = self.kit
        self.seal_bundle()
        verified = self.verify_bundle()
        for mode in ("static", "pie"):
            self.cmake_profiles(mode)
            cmake = self.profiles / f"toolchain-cxx-{mode}.cmake"
            previous = cmake.read_bytes()
            self.run_command([sys.executable, self.sdk / "tools/dunit_sdk.py",
                              "--sysroot", self.sysroot, "--output", self.profiles,
                              "--cxx-meson", mode], contains=f"generated meson-cxx-{mode}.cross")
            self.assertEqual(cmake.read_bytes(), previous)
        self.kit = self.root / "relocated SDK and Meson cross files"
        original.rename(self.kit)
        self.sdk = self.kit / "installed SDK"
        env = {"DUNIT_LLVM_BIN": str(self.llvm)}
        for mode, kind in (("static", 2), ("pie", 3)):
            with self.subTest(mode=mode):
                cxx = self.profiles / f"dunit-cxx-{mode}"
                ar = self.profiles / f"dunit-ar-{mode}"
                cross = (self.profiles / f"meson-cxx-{mode}.cross").read_text()
                for required in ("@DIRNAME@", "../installed SDK/sysroot", cxx.name, ar.name,
                                 "system = 'dunit'", "needs_exe_wrapper = true", "cpp_std = 'c++20'"):
                    self.assertIn(required, cross)
                self.assertNotIn(str(original), cross)
                self.run_command([cxx, "-x", "c++", "-E", "-dM", "-"], extra_env=env,
                                 contains="#define __cplusplus 202002L")
                event = self.events()[-1]
                self.assertEqual(event["program"], "clang++")
                self.assertIn(f"--target={TARGET}", event["args"])
                self.assertIn(f"--sysroot={self.sysroot}", event["args"])
                self.assertEqual(event["search"], [])
                self.run_command([cxx, "-xc++", "-E", "-v", "-"], extra_env=env,
                                 contains=str(self.sysroot / "include"))
                self.run_command([cxx, "-Wl,--version"], extra_env=env, contains=f"LLD {LLVM_VERSION}")
                self.run_command([cxx, "-Wl,-v"], extra_env=env, contains=f"LLD {LLVM_VERSION}")
                self.put(self.project / "target.p/generated.h", b"/* fixture */\n")
                self.run_command([cxx, "-Itarget.p", "-fdiagnostics-color=always",
                                  "-U_FORTIFY_SOURCE", "-fpermissive", "-Werror=unused-command-line-argument",
                                  "-MD", "-MQ", "main.o", "-MF", "main.o.d",
                                  "-c", "main.cpp", "-o", "main.o"], extra_env=env)
                self.assertIn("-Itarget.p", self.events()[-1]["args"])
                self.run_command([ar, "csrDT", "libproject.a", "main.o"], extra_env=env)
                self.assertEqual(self.events()[-1]["args"][0], "csrD")
                self.assertEqual((self.project / "libproject.a").read_bytes()[:8], b"!<arch>\n")
                self.run_command([cxx, "main.o", "-Wl,--start-group", "libproject.a"],
                                 extra_env=env, status=1, contains="unterminated archive group")
                self.run_command([cxx, "-Wl,--no-undefined", "-Wl,-O1", "main.o",
                                  "-Wl,--start-group", "libproject.a", "-Wl,--end-group",
                                  "-o", "fixture"], extra_env=env)
                event = self.events()[-1]
                self.assertEqual(event["program"], "ld.lld")
                self.assertIn("-O1", event["args"])
                self.assertIn("--no-undefined", event["args"])
                group_at = event["args"].index("--start-group")
                self.assertEqual(event["args"][group_at:group_at + 3],
                                 ["--start-group", str(self.project / "libproject.a"), "--end-group"])
                self.assert_link_metadata(self.project / "fixture", kind)
        self.assertNotIn(str(original), self.record.read_text())
        self.assertEqual(self.verify_bundle(), verified)

    def test_default_c_cross_files_and_legacy_source_build(self):
        self.generate()
        directory = self.profiles
        original = {path.name: path.read_bytes() for path in directory.iterdir()}
        self.assertEqual(set(original), {"toolchain.cmake", "meson.cross", "config.site",
                                        "profile.json", "sdk.json", "musl-COPYRIGHT"})
        self.assertNotIn(b"CMAKE_CXX_COMPILER", original["toolchain.cmake"])
        self.assertEqual(json.loads(original["sdk.json"])["profile"], "static")
        self.generate("static")
        self.assertEqual({name: (directory / name).read_bytes() for name in original}, original)
        for flag, kind in (([], 2), (["--pie"], 3)):
            self.run_command([sys.executable, self.sdk / "tools/sdk/dunit_cxx.py", "--sysroot",
                              self.sysroot, "--llvm-bin", self.llvm, *flag, "main.cpp", "-o", "old-elf"])
            self.assert_link_metadata(self.project / "old-elf", kind)

    def test_reject_stale_profile_and_wrong_llvm_before_compile(self):
        self.generate("static")
        self.put(self.sysroot / "lib/crti.o", elf(1) + b"changed")
        self.consumer("static", "-c", "main.cpp", "-o", "out.o", status=2, contains="inputs changed")
        self.assertEqual(self.events(), [])
        self.assertFalse((self.project / "out.o").exists())
        self.generate("static")
        self.consumer("static", "-c", "main.cpp", "-o", "out.o", status=2, contains=LLVM_VERSION,
                      extra_env={"CPP20_CLANG_VERSION": "0.1.0"})
        self.assertEqual([event["args"] for event in self.events()], [["--version"]])
        data = json.loads(self.profile("static").read_text())
        data["sysroot"] = str(self.sysroot)
        self.profile("static").write_text(json.dumps(data))
        self.consumer("static", "-c", "main.cpp", "-o", "out.o", status=2, contains="invalid Dunit")

    def test_opt_in_matches_full_llvm_version_token(self):
        self.generate("static")
        for prefix in ("CLANG", "LLD"):
            for suffix in ("-rc1", ".1", "git"):
                with self.subTest(tool=prefix, suffix=suffix):
                    before = len(self.events())
                    self.consumer("static", "-c", "main.cpp", "-o", "out.o", status=2,
                                  contains=LLVM_VERSION,
                                  extra_env={f"CPP20_{prefix}_VERSION": LLVM_VERSION + suffix})
                    self.assertTrue(all(event["args"] == ["--version"] for event in self.events()[before:]))
                    self.assertFalse((self.project / "out.o").exists())
        self.consumer("static", "-c", "main.cpp", "-o", "out.o")
        self.assertEqual((self.project / "out.o").read_bytes(), elf(1))
        # The old one-shot parser still accepts the same prefix banner it did
        # before this profile. Ordinary official parenthetical banners work in both.
        self.run_command([sys.executable, self.sdk / "tools/sdk/dunit_cxx.py", "--sysroot",
                          self.sysroot, "--llvm-bin", self.llvm, "main.cpp", "-o", "legacy"],
                         extra_env={"CPP20_CLANG_VERSION": LLVM_VERSION + "-rc1"})
        self.assert_link_metadata(self.project / "legacy", 2)

    def test_profile_requires_correct_runtime_and_contained_headers(self):
        header = self.sysroot / "include/string.h"
        header.unlink()
        self.generate("static", status=2, contains="include/string.h")
        self.put(header, b"/* fixture */\n")
        self.generate("static", output=self.sysroot / "profiles", status=2, contains="outside the sysroot")
        # A static-only sysroot is still sufficient for the static profile.
        loader = self.sysroot / "lib" / Path(INTERPRETER).name
        loader.unlink()
        self.generate("static")
        self.generate("pie", status=2, contains=loader.name)
        self.put(loader, elf(3) + b"different")
        self.generate("pie", status=2, contains="loader and link-time libc.so differ")
        (self.sysroot / "include/dunit/host-stdio.h").symlink_to(self.project / "bridge.h")
        self.generate("static", status=2, contains="escapes Dunit sysroot")
        self.assertFalse(self.profile("pie").exists())
        self.assertEqual(self.events(), [])

    def test_reject_ordinary_input_mismatch_and_preserve_existing_output(self):
        self.generate("static")
        self.put(self.project / "bad.o", b"not an ELF")
        self.put(self.project / "thin.a", b"!<thin>\n")
        self.put(self.project / "good.o", elf(1))
        self.put(self.project / "existing", b"keep me")
        self.consumer("static", "--link-only", "bad.o", "-o", "existing", status=2, contains="ELF type 1")
        self.consumer("static", "--link-only", "thin.a", "-o", "existing", status=2, contains="not thin")
        self.consumer("static", "-c", "main.cpp", "-o", self.profile("static"), status=2,
                      contains="may not replace")
        self.consumer("static", "--pie", "-c", "main.cpp", "-o", "existing", status=2,
                      contains="selects the link mode")
        self.assertEqual(self.events(), [])
        self.consumer("static", "--link-only", "good.o", "-o", "existing", status=37,
                      contains="C++20 build failed", extra_env={"CPP20_FAIL_LINK": "1"})
        self.assertEqual((self.project / "existing").read_bytes(), b"keep me")
        self.assertEqual(list(self.project.glob(".dunit-cxx-*")), [])

    def test_bad_link_table_does_not_replace_output(self):
        self.generate("pie")
        self.put(self.project / "good.o", elf(1))
        existing = self.project / "existing"
        self.put(existing, b"keep me")
        for shape, reason in (
            ("oversized-phdr", "inconsistent PT_PHDR: expected offset 0x40 and exactly 448"),
            ("duplicate-phdr", "inconsistent PT_PHDR"),
            ("wrong-phdr-address", "lacks a consistent file-backed LOAD mapping"),
            ("unmapped-table", "lacks a consistent file-backed LOAD mapping"),
            ("short-load-memsz", "invalid ELF program-header table mapping"),
            ("out-of-file-table", "invalid ELF program-header table"),
            ("too-many-phdrs", "invalid ELF program-header table"),
        ):
            with self.subTest(shape=shape):
                before = len(self.events())
                self.consumer("pie", "--link-only", "good.o", "-o", existing, status=2,
                              contains=reason, extra_env={"CPP20_LINK_SHAPE": shape})
                self.assertEqual([e["program"] for e in self.events()[before:]
                                  if e["args"] != ["--version"]], ["ld.lld"])
                self.assertEqual(existing.read_bytes(), b"keep me")
                self.assertEqual(list(self.project.glob(".dunit-cxx-*")), [])
        self.consumer("pie", "--link-only", "good.o", "-o", existing)
        self.assert_link_metadata(existing, 3)

    def test_absent_declared_phdr_matches_kernel_fallback_rules(self):
        self.put(self.project / "good.o", elf(1))
        for mode, shape, kind in (("static", "static-unmapped-table", 2),
                                  ("pie", "no-phdr", 3)):
            with self.subTest(mode=mode):
                self.generate(mode)
                self.consumer(mode, "--link-only", "good.o", "-o", "image",
                              extra_env={"CPP20_LINK_SHAPE": shape})
                self.assert_link_metadata(self.project / "image", kind)


if __name__ == "__main__":
    unittest.main()
