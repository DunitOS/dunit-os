#!/usr/bin/env python3
"""Exercise the producer gates with local fixtures, without fetching or running guest code."""

from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest import mock

import build_installed_native_c as native


RELEASE_PIN = "258074c61a33e3aec42499873667a3c00bafe9b4"
LAST_PIN = "6a5be66687068e96f5517d085a892a70b5198c2e"
PREVIOUS_PIN = "ecf96b8b191b2ce741bdaa476242c57d4c31b1b2"
EARLIER_PIN = "cd16d84424a4ee360659853b979c895868b6ecfe"
OLDER_PIN = "7492af8fcdc070c546769403091930f7b55add76"


class ProducerTests(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory(prefix="installed-native-c-host-")
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name).resolve()
        self.env = native.build_environment()

    def test_release_lock_matches_repository_gitlink(self):
        # A reviewed gitlink update must also update the explicit release lock;
        # mocked producer tests alone cannot detect a stale lock in the tree.
        self.assertEqual(native.MUSL_COMMIT, RELEASE_PIN)
        gitlink = native.git(native.ROOT, "ls-tree", "HEAD", "--", str(native.MUSL_PATH), env=self.env)
        self.assertEqual(gitlink, f"160000 commit {RELEASE_PIN}\t{native.MUSL_PATH}")

    def test_accepts_the_exact_current_release_gitlink(self):
        producer = self.root / native.MUSL_PATH / "tools/dunit/build-libc.sh"
        producer.parent.mkdir(parents=True)
        producer.write_text("#!/bin/sh\nexit 99\n")
        producer.chmod(0o755)
        source = str(self.root / native.MUSL_PATH)
        gitlink = f"160000 commit {RELEASE_PIN}\t{native.MUSL_PATH}"
        with mock.patch.object(native, "git", side_effect=[gitlink, native.MUSL_URL, source, RELEASE_PIN, ""]):
            self.assertEqual(native.verify_submodule(self.root, self.env), producer)

    def test_refuses_wrong_gitlink_before_considering_any_compiler(self):
        for revision in (LAST_PIN, PREVIOUS_PIN, EARLIER_PIN, OLDER_PIN, "f" * 40):
            with self.subTest(revision=revision), mock.patch.object(
                native, "git", return_value=f"160000 commit {revision}\t{native.MUSL_PATH}"
            ) as git:
                with self.assertRaisesRegex(RuntimeError, RELEASE_PIN):
                    native.verify_submodule(self.root, self.env)
                git.assert_called_once_with(self.root, "ls-tree", "HEAD", "--", str(native.MUSL_PATH), env=self.env)

    def test_absent_and_modified_submodule_are_not_permitted(self):
        producer = self.root / native.MUSL_PATH / "tools/dunit/build-libc.sh"
        gitlink = f"160000 commit {RELEASE_PIN}\t{native.MUSL_PATH}"
        with mock.patch.object(native, "git", side_effect=[gitlink, "https://example.invalid/musl.git"]):
            with self.assertRaisesRegex(RuntimeError, "unexpected Dunit musl fork URL"):
                native.verify_submodule(self.root, self.env)
        with mock.patch.object(native, "git", side_effect=[gitlink, native.MUSL_URL]):
            with self.assertRaisesRegex(RuntimeError, "no fetch was attempted"):
                native.verify_submodule(self.root, self.env)
        producer.parent.mkdir(parents=True)
        producer.write_text("#!/bin/sh\nexit 99\n")
        producer.chmod(0o755)
        source = str(self.root / native.MUSL_PATH)
        for revision, status, message in [(PREVIOUS_PIN, "", "gitlink"), (RELEASE_PIN, " M file", "clean")]:
            with self.subTest(revision=revision, status=status), mock.patch.object(
                native, "git", side_effect=[gitlink, native.MUSL_URL, source, revision, status]
            ):
                with self.assertRaisesRegex(RuntimeError, message):
                    native.verify_submodule(self.root, self.env)

    def test_static_only_sysroot_and_escape_are_refused(self):
        for name in ("bin/dunit-cc", "include/stdio.h", "include/dunit/syscall.h", "lib/libc.a"):
            path = self.root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(b"not a real artifact; check discovery only")
        driver = self.root / "bin/dunit-cc"
        with self.assertRaisesRegex(RuntimeError, "dunit-cc"):
            native.verify_sysroot(self.root)
        driver.chmod(0o755)
        with self.assertRaisesRegex(RuntimeError, r"missing lib/libc\.so"):
            native.verify_sysroot(self.root)
        (self.root / "lib/libc.so").symlink_to(__file__)
        with self.assertRaisesRegex(RuntimeError, r"external.*lib/libc\.so"):
            native.verify_sysroot(self.root)

    def test_commands_use_only_pinned_wrapper_and_absolute_guest_runpath(self):
        compiler = self.root / "sysroot/bin/dunit-cc"
        output = self.root / "out"
        commands = native.build_commands(self.root, compiler, output)
        self.assertEqual(len(commands), 4)
        for command in commands:
            self.assertEqual(command[0], str(compiler))
            self.assertIn("-Wl,--enable-new-dtags,-rpath,/system/lib", command)
        self.assertIn("-dynamic", commands[2])
        self.assertIn("-no-pie", commands[3])
        self.assertEqual(native.build_environment({"CC": "cc", "CPATH": "/bad", "DUNIT_MUSL_BUILDDIR": "/bad"}),
                         {"CC": "cc", "LC_ALL": "C"})

    def make_elf(self, interpreter, runpath):
        # A synthetic link-format fixture, not a Linux library or a runtime
        # substitute. No host startfiles/libc and no execution of these ELFs.
        dep = self.root / "dep.c"
        app = self.root / "app.c"
        dep.write_text("void sdk_fixture_symbol(void) {}\n")
        app.write_text("extern void sdk_fixture_symbol(void); void _start(void) { sdk_fixture_symbol(); }\n")
        subprocess.run(["cc", "-nostdlib", "-shared", "-fPIC", f"-Wl,-soname,{native.DEP}",
                        "-o", str(self.root / native.DEP), str(dep)], env=self.env, check=True)
        program = self.root / "program"
        subprocess.run(["cc", "-nostdlib", "-fPIE", "-pie", f"-Wl,--dynamic-linker,{interpreter}",
                        f"-Wl,--enable-new-dtags,-rpath,{runpath}", "-o", str(program), str(app),
                        "-L" + str(self.root), "-ldunit_test_dep"], env=self.env, check=True)
        return program

    def test_elf_validation_distinguishes_native_and_wrong_runtime_paths(self):
        interpreter = f"/system/lib/{native.INTERPRETER}"
        native.verify_elf(self.make_elf(interpreter, "/system/lib"), 3, True, True, {native.DEP}, self.env)
        with self.assertRaisesRegex(RuntimeError, "interpreter"):
            native.verify_elf(self.make_elf(f"/lib/{native.INTERPRETER}", "/system/lib"),
                              3, True, True, {native.DEP}, self.env)
        with self.assertRaisesRegex(RuntimeError, "search path"):
            native.verify_elf(self.make_elf(interpreter, "/persist"), 3, True, True, {native.DEP}, self.env)

    def test_output_pair_rolls_back_if_unrecognized_destination_exists(self):
        staged = self.root / "stage"
        output = self.root / native.OUTPUT_NAME
        sysroot = self.root / native.SYSROOT_NAME
        for folder in (staged / native.SYSROOT_NAME, staged / native.OUTPUT_NAME, sysroot, output):
            folder.mkdir(parents=True, exist_ok=True)
        (sysroot / native.OWNED_MARKER).write_bytes(native.OWNED_BYTES)
        (sysroot / "old-sysroot").touch()
        (output / "unrelated").touch()
        with self.assertRaisesRegex(RuntimeError, "unrecognized"):
            native.publish(staged, output, sysroot)
        self.assertTrue((sysroot / "old-sysroot").is_file())
        self.assertTrue((output / "unrelated").is_file())
        self.assertTrue((staged / native.SYSROOT_NAME).is_dir())


if __name__ == "__main__":
    unittest.main()
