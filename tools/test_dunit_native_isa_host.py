#!/usr/bin/env python3
"""Exercise the packaged C compiler policy without running target code."""
import os
from pathlib import Path
import re
import shlex
import shutil
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import ensure_musl_sysroot as sysroot


class NativeIsa(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        gcc = shutil.which("gcc")
        self.assertIsNotNone(gcc)
        self.default_v3 = self.root / "configured-default-v3"
        self.default_v3.write_text(f'#!/bin/sh\nexec {shlex.quote(gcc)} -march=x86-64-v3 "$@"\n')
        self.default_v3.chmod(0o755)
        self.env = dict(os.environ, DUNIT_HOST_CC=str(self.default_v3))
        self.c = self.root / "ordinary-bits.c"
        self.c.write_text("unsigned long keep(unsigned long x, unsigned long m) { return x & ~m; }\n")

    def compiler(self, path, *args):
        return subprocess.check_output([str(path), *args], env=self.env, text=True)

    def test_explicit_baseline_overrides_v3_default_in_actual_emitted_code(self):
        before = self.compiler(self.default_v3, "-dM", "-E", "-x", "c", str(self.c))
        after = self.compiler(sysroot.NATIVE_CC, "-dM", "-E", "-x", "c", str(self.c))
        self.assertIn("#define __BMI__ 1", before)
        self.assertIn("#define __BMI2__ 1", before)
        self.assertIn("#define __x86_64__ 1", after)
        self.assertIn("#define __SSE2__ 1", after)
        for macro in ("__BMI__", "__BMI2__", "__AVX__", "__AVX2__"):
            self.assertNotIn(f"#define {macro} ", after)

        higher = self.compiler(self.default_v3, "-O2", "-S", "-o", "-", str(self.c))
        generic = self.compiler(sysroot.NATIVE_CC, "-O2", "-S", "-o", "-", str(self.c))
        self.assertRegex(higher, r"(?m)^\s+andn[qwl]?\s")
        self.assertNotRegex(generic, r"(?m)^\s+andn[qwl]?\s")

    def test_rejects_explicit_feature_and_keeps_non_isa_options(self):
        result = subprocess.run([str(sysroot.NATIVE_CC), "-mbmi", "-x", "c", "-E", str(self.c)],
                                env=self.env, capture_output=True, text=True)
        self.assertEqual(result.returncode, 2)
        self.assertIn("packaged x86-64 baseline", result.stderr)
        compile_text = self.compiler(sysroot.NATIVE_CC, "-m64", "-mno-red-zone", "-g", "-O2", "-S",
                                     "-o", "-", str(self.c))
        self.assertRegex(compile_text, r"(?m)^keep:")
        options = self.compiler(sysroot.NATIVE_CC, "--report-dunit-isa")
        self.assertIn("compiler default: -march=x86-64-v3 -mbmi[enabled]", options)
        self.assertIn("packaged target: -march=x86-64 -mbmi[disabled]", options)

    def test_target_environment_does_not_change_original_or_leak_live_link_map(self):
        host = {"CC": str(self.default_v3), "CFLAGS": "-O2 -g", "DUNIT_TCC_LINK_MAP": "/private/map"}
        target = sysroot.native_cc_environment(host)
        self.assertEqual(host["CC"], str(self.default_v3))
        self.assertEqual(target["CC"], str(sysroot.NATIVE_CC))
        self.assertEqual(target["DUNIT_HOST_CC"], str(self.default_v3))
        self.assertEqual(target["CFLAGS"], "-O2 -g")
        self.assertNotIn("DUNIT_TCC_LINK_MAP", target)
        self.assertEqual(sysroot.native_cc_environment(target), target)

    def test_native_fingerprint_includes_target_policy_and_compiler_runtime(self):
        source = self.root / "source"
        source.mkdir()
        subprocess.run(["git", "init", "-q", str(source)], check=True)
        (source / "source.c").write_text("int source;\n")
        override = self.root / "policy"
        archive = self.root / "libgcc.a"
        archive.write_bytes(b"synthetic fingerprint data")
        with patch.object(sysroot, "NATIVE_CC", override), patch.dict(os.environ, {"CC": str(self.default_v3)}):
            override.write_text(f'#!/bin/sh\nprintf "%s\\n" "{archive}"\n')
            override.chmod(0o755)
            plain = sysroot.fingerprint(source)
            first = sysroot.fingerprint(source, native=True)
            self.assertEqual(first, sysroot.fingerprint(source, native=True))
            override.write_text(override.read_text() + "# revised baseline policy\n")
            second = sysroot.fingerprint(source, native=True)
            self.assertNotEqual(second, first)
            archive.write_bytes(b"changed runtime")
            self.assertNotEqual(second, sysroot.fingerprint(source, native=True))
            self.assertEqual(plain, sysroot.fingerprint(source))

    def test_official_make_uses_the_target_compiler_only_for_guest_c(self):
        repo = sysroot.NATIVE_CC.parent.parent
        target_cc = f'DUNIT_HOST_CC="{self.default_v3}" CC="{sysroot.NATIVE_CC}"'
        dunit_cc = f'"{repo}/build/dunit-sysroot/bin/dunit-cc"'

        def dry_run(goal, profile="full"):
            return subprocess.check_output(
                ["make", "--no-print-directory", "-n", goal, f"CC={self.default_v3}",
                 f"IMAGE_PROFILE={profile}"],
                cwd=repo, text=True, env=dict(self.env, MAKEFLAGS="", MFLAGS=""),
            )

        plan = dry_run("userspace")
        commands = [" ".join(line.split()) for line in re.split(r"[;\n]", plan.replace("\\\n", " "))]
        direct = [line for line in commands if f"{dunit_cc} -" in line and "--cc" not in line]
        self.assertGreaterEqual(len(direct), 9)  # app, both test families, DSO and pressure
        self.assertTrue(all(line.startswith(f"{target_cc} {dunit_cc} ") for line in direct), direct)
        self.assertIn(f'{target_cc} "{sysroot.NATIVE_CC}" -ffreestanding', plan)
        self.assertIn(f"{target_cc} python3 tools/ensure_posix_sockets.py", plan)
        self.assertIn(f"{target_cc} python3 tools/libc_test.py build --cc {dunit_cc}", plan)
        self.assertIn(f"CC={self.default_v3} python3 tools/ensure_musl_sysroot.py", plan)
        self.assertIn(f"CC={self.default_v3} python3 tools/ensure_tcc.py", plan)

        for name in ("musl_fileops", "musl_direxcl", "musl_native_fd", "musl_thread_stress"):
            self.assertRegex(plan, rf"(?m)for prog in [^\n;]*\b{name}\b")
        self.assertRegex(dry_run("musl-ldso-fixtures"), re.escape(f"{target_cc} {dunit_cc} -shared"))
        minimal = dry_run("iso", "minimal")
        self.assertNotIn(target_cc, minimal)
        # The final native kernel C HAL unit was removed. The host-selected
        # compiler must build Limine itself, not any freestanding kernel C.
        self.assertNotIn(f"{self.default_v3} -ffreestanding -fno-stack-protector", minimal)
        self.assertNotRegex(minimal, r"(?:gcc|clang|cc) [^\n]*-c hal/src/[^\n]*\.c")
        self.assertNotRegex(minimal, r"(?m)^\s*nasm\b")
        self.assertIn("--release", minimal)
        self.assertRegex(minimal, r"(?m)^\S*ld\.lld --gc-sections -T kernel/linker\.ld -o build/kernel\.elf build/kernel\.o$")
        self.assertIn(f"{self.default_v3} -O2 -o limine/limine limine/limine.c", minimal)

    def test_link_provenance_counts_only_archive_members_without_paths(self):
        link_map = self.root / "tcc.map"
        link_map.write_text(
            "LOAD /private/log/unused/libgcc.a\n"
            " /private/log/gcc/libgcc.a(_helper.o) used\n"
            " /private/log/gcc/libgcc.a(_helper.o) again\n"
            " /private/log/gcc/libgcc_eh.a(unwind.o) used\n"
            " /private/log/musl/libc.a(vfprintf.lo) used\n"
        )
        summary = self.compiler(sysroot.NATIVE_CC, "--report-dunit-link-map", str(link_map))
        self.assertIn("TCC linked compiler members: 2", summary)
        self.assertIn("libgcc.a(_helper.o)", summary)
        self.assertIn("libgcc_eh.a(unwind.o)", summary)
        self.assertNotIn("private", summary)
        self.assertNotIn("vfprintf", summary)


if __name__ == "__main__":
    unittest.main()
