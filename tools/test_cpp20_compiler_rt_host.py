#!/usr/bin/env python3
"""Check the compiler-rt recipe's source and output contracts without LLVM."""

import hashlib
from pathlib import Path
import sys
import tarfile
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent / "sdk/runtime"))
import build_compiler_rt as recipe
import prepare_builtins_smoke as smoke


class BuiltinsRecipeTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)

    def test_bad_release_digest_is_rejected_before_extraction(self):
        archive = self.root / "source.tar.xz"
        archive.write_bytes(b"not the release")
        with self.assertRaisesRegex(ValueError, "LLVM source SHA-256 mismatch"):
            recipe.extract_source(archive, self.root / "extracted")
        self.assertFalse((self.root / "extracted").exists())

    def test_source_filter_only_extracts_upstream_build_inputs(self):
        input_file = self.root / "file"
        input_file.write_text("test fixture\n")
        archive = self.root / "source.tar.xz"
        with tarfile.open(archive, "w:xz") as files:
            for name in ("compiler-rt/lib/builtins/CMakeLists.txt", "cmake/Modules/demo.cmake",
                         "third-party/siphash/include/demo.h", "clang/unneeded"):
                files.add(input_file, arcname=f"{recipe.SOURCE_ROOT}/{name}")
        digest = hashlib.sha256(archive.read_bytes()).hexdigest()
        with patch.object(recipe, "SOURCE_SHA256", digest):
            tree = recipe.extract_source(archive, self.root / "extracted")
        self.assertEqual((tree / "compiler-rt/lib/builtins/CMakeLists.txt").read_text(),
                         input_file.read_text())
        self.assertTrue((tree / "cmake/Modules/demo.cmake").is_file())
        self.assertTrue((tree / "third-party/siphash/include/demo.h").is_file())
        self.assertFalse((tree / "clang").exists())

    def test_suite_will_not_overwrite_existing_output(self):
        output = self.root / "previous"
        output.mkdir()
        (output / "evidence").write_text("keep this")
        with self.assertRaisesRegex(ValueError, "output directory already exists"):
            recipe.build(self.root, self.root, self.root, output, 1)
        with self.assertRaisesRegex(ValueError, "smoke output directory already exists"):
            smoke.prepare(self.root, self.root, self.root, output)
        self.assertEqual((output / "evidence").read_text(), "keep this")

    def test_recipe_will_not_publish_inside_a_sealed_sdk(self):
        sdk_root = self.root / "installed"
        sysroot = sdk_root / "sysroot"
        sysroot.mkdir(parents=True)
        (sdk_root / "sdk-manifest.json").touch()
        with self.assertRaisesRegex(ValueError, "outside the sysroot and sealed SDK"):
            recipe.build(self.root, sysroot, self.root, sdk_root / "runtime", 1)
        self.assertFalse((sdk_root / "runtime").exists())

    def test_probe_rejects_spaces_before_building(self):
        sysroot = self.root / "sysroot"
        sysroot.mkdir()
        with self.assertRaisesRegex(ValueError, "without spaces or quotes"):
            recipe.build(self.root, sysroot, self.root, self.root / "spaced parent/out", 1)

    def test_compile_database_requires_the_actual_target_and_pic_flags(self):
        flags = "--no-default-config -fPIC -nostdinc -fno-builtin -fvisibility=hidden"
        for triple in ("--target=" + recipe.sdk.TARGET, "-target " + recipe.sdk.TARGET):
            command = "clang " + flags + " " + triple
            recipe.check_compile_commands([{"command": command, "file": "sample.c"}])
            for bad in (command.replace("-fPIC", ""), command.replace(recipe.sdk.TARGET, "x86_64-linux")):
                with self.assertRaisesRegex(ValueError, "missing Dunit target or PIC"):
                    recipe.check_compile_commands([{"command": bad, "file": "sample.c"}])

    def test_readelf_metadata_forces_c_locale_only_for_the_command(self):
        binary = self.root / "fixture"
        env = {"LC_ALL": "ru_RU.utf8", "LANG": "ru_RU.utf8", "PATH": "/toolchain/bin"}
        with patch.object(smoke.subprocess, "check_output", return_value="headers") as run:
            self.assertEqual(smoke.readelf_metadata(binary, env), "headers")
        run.assert_called_once_with(
            ["readelf", "--wide", "-l", "-d", binary],
            env={**env, "LC_ALL": "C"}, text=True,
        )
        self.assertEqual(env["LC_ALL"], "ru_RU.utf8")

    def test_smoke_refuses_mismatched_runtime_metadata(self):
        package = self.root / "package"
        package.mkdir()
        (self.root / "sysroot").mkdir()
        (package / recipe.ARCHIVE).write_bytes(b"!<arch>\n")
        (package / "build.json").write_text("{}")
        with self.assertRaisesRegex(ValueError, "builtins package or archive identity mismatch"):
            smoke.prepare(self.root / "sysroot", self.root, package, self.root / "overlay")


if __name__ == "__main__":
    unittest.main()
