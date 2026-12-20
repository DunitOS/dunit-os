#!/usr/bin/env python3
"""Check optional native-C image packing without a guest or the musl fork."""

import hashlib
import json
import os
from pathlib import Path
import struct
import subprocess
import unittest
from unittest.mock import patch

import build_installed_native_c as producer
import install_disk
import installed_system
import test_installed_system_image as session


FLAG = "--installed-native-c-v1"
FULL_LIMIT = 32 * 1024**2
INSTALL_PATHS = {
    producer.PIE: "/apps/native-c/bin/musl_ldso",
    producer.NOPIE: "/apps/native-c/bin/musl_ldso_nopie",
    producer.INTERPRETER: "/system/lib/ld-musl-x86_64.so.1",
    "libc.so": "/system/lib/libc.so",
    producer.DEP: "/system/lib/libdunit_test_dep.so",
    producer.PLUGIN: "/system/lib/libdunit_test_plugin.so",
}


class ImageTests(unittest.TestCase):
    def setUp(self):
        # Reuse the stock-session partition/ESP fixture, not its test methods.
        self.fixture = session.InstalledSystemImageTest()
        self.fixture.setUp()
        self.addCleanup(self.fixture.doCleanups)
        self.root = self.fixture.root
        self.write = self.fixture.write
        self.out = self.root / "build/installed-native-c"
        manifest = installed_system.NATIVE_C_MANIFEST
        self.write(manifest, (session.ROOT / manifest).read_bytes())
        self.make_payloads()

    def make_payloads(self):
        # These are link-format fixtures, not a Linux runtime: use no host
        # startup objects or libc, and never execute the generated ELFs.
        self.out.mkdir()
        library = self.write("lib.c", b"void fixture_libc(void) {}\n")
        dep = self.write("dep.c", b"void fixture_dep(void) {}\n")
        plugin = self.write("plugin.c", b"extern void fixture_dep(void); void plugin(void) { fixture_dep(); }\n")
        app = self.write("app.c", b"extern void fixture_libc(void), fixture_dep(void);\n"
                         b"void _start(void) { fixture_libc(); fixture_dep(); }\n")
        runpath = "-Wl,--enable-new-dtags,-rpath,/system/lib"
        search = f"-L{self.out}"
        dep_arg = f"-l:{producer.DEP}"
        interpreter = f"-Wl,--dynamic-linker,/system/lib/{producer.INTERPRETER}"

        def link(output, *args):
            subprocess.run(["cc", "-nostdlib", "-Wl,-z,noexecstack", *args, "-o", str(self.out / output)],
                           env=producer.build_environment(), check=True)

        link("libc.so", "-fPIC", "-shared", "-Wl,-soname,libc.so", str(library))
        (self.out / producer.INTERPRETER).write_bytes((self.out / "libc.so").read_bytes())
        link(producer.DEP, "-fPIC", "-shared", runpath, f"-Wl,-soname,{producer.DEP}", str(dep))
        link(producer.PLUGIN, "-fPIC", "-shared", runpath, f"-Wl,-soname,{producer.PLUGIN}",
             str(plugin), search, dep_arg)
        link(producer.PIE, "-fPIE", "-pie", runpath, interpreter, str(app), search, dep_arg, "-l:libc.so")
        link(producer.NOPIE, "-fno-pie", "-no-pie", runpath, interpreter, str(app), search, dep_arg, "-l:libc.so")
        self.write_provenance()

    def write_provenance(self):
        artifacts = {}
        for name in producer.ARTIFACTS:
            data = (self.out / name).read_bytes()
            artifacts[name] = {"bytes": len(data), "sha256": hashlib.sha256(data).hexdigest()}
        info = {"target": "x86_64-dunit", "musl_commit": producer.MUSL_COMMIT, "artifacts": artifacts}
        (self.out / "artifacts.json").write_text(json.dumps(info))

    def load(self, **args):
        return installed_system.load_installed_system(self.root, FULL_LIMIT, **args)

    def assert_rejected(self, reason):
        with self.fixture.cli([FLAG]), self.assertRaisesRegex(RuntimeError, reason):
            install_disk.main()
        self.assertFalse(self.fixture.output.exists())
        self.assertIsNone(self.fixture.staged)
        self.fixture.assert_clean_stage()

    def test_exact_system_additions_and_no_data_esp_or_static_changes(self):
        with self.fixture.cli():
            self.assertEqual(install_disk.main(), 0)
        stock = self.fixture.output
        stock_system = session.read_partition(stock, 2)
        stock_data = session.read_partition(stock, 3)
        stock_esp = dict(self.fixture.copy)
        self.fixture.output = self.root / "native.img"
        with self.fixture.cli([FLAG]):
            self.assertEqual(install_disk.main(), 0)

        magic, nodes = session.read_partition(self.fixture.output, 2)
        self.assertEqual(magic, b"DUNITFS2")
        self.assertEqual(session.read_partition(self.fixture.output, 3), stock_data)
        self.assertEqual(self.fixture.copy, stock_esp)
        self.assertTrue(all(nodes[name] == value for name, value in stock_system[1].items()))
        self.assertEqual({name for name, (_, data) in nodes.items() if data is not None}
                         - set(stock_system[1]), set(INSTALL_PATHS.values()))
        self.assertLessEqual(len(nodes), install_disk.DUNITFS_MAX_NODES)
        for name, path in INSTALL_PATHS.items():
            mode = 0o755 if name in {producer.PIE, producer.NOPIE, producer.INTERPRETER} else 0o644
            self.assertEqual(nodes[path], (mode, (self.out / name).read_bytes()))
        self.fixture.assert_clean_stage()

    def test_missing_file_or_symlink_never_falls_back_to_stock(self):
        loader = self.out / producer.INTERPRETER
        loader.unlink()
        self.assert_rejected("invalid installed native-C artifact: ld-musl")
        loader.symlink_to(self.out / "libc.so")
        self.assert_rejected("invalid installed native-C artifact: ld-musl")
        self.assertIsNotNone(self.load())  # Default does not inspect add-on artifacts.

    def test_declared_roles_cannot_override_paths_or_select_other_sources(self):
        path = self.root / installed_system.NATIVE_C_MANIFEST
        spec = json.loads(path.read_bytes())
        spec["entries"]["/system/bin/init"] = spec["entries"].pop(INSTALL_PATHS[producer.PIE])
        path.write_text(json.dumps(spec))
        self.assert_rejected("layout or role")
        spec["entries"][INSTALL_PATHS[producer.PIE]] = spec["entries"].pop("/system/bin/init")
        spec["entries"][INSTALL_PATHS[producer.PIE]]["artifact"] = "../../userspace/init"
        path.write_text(json.dumps(spec))
        self.assert_rejected("layout or role")

    def test_wrong_pin_tamper_and_loader_libc_mismatch_fail_before_staging(self):
        manifest = self.out / "artifacts.json"
        initial = manifest.read_text()
        manifest.write_text(initial.replace(producer.MUSL_COMMIT, "f" * 40))
        self.assert_rejected("pinned Dunit musl")
        manifest.write_text(initial)
        loader = self.out / producer.INTERPRETER
        loader.write_bytes(loader.read_bytes() + b"\x00")
        self.assert_rejected("does not match provenance")
        self.write_provenance()
        self.assert_rejected("does not match libc.so")

    def test_elf_type_interpreter_and_runpath_are_checked_even_with_matching_hashes(self):
        app = self.out / producer.PIE
        initial = app.read_bytes()
        for old, new, diagnostic in (
            (b"/system/lib/ld-musl", b"/persist/ld/ld-musl", "interpreter"),
            (b"/system/lib\x00", b"/persist/ld\x00", "search path"),
        ):
            with self.subTest(diagnostic):
                self.assertIn(old, initial)
                self.assertEqual(len(old), len(new))
                app.write_bytes(initial.replace(old, new))
                self.write_provenance()
                self.assert_rejected(diagnostic)
        wrong_type = bytearray(initial)
        struct.pack_into("<H", wrong_type, 16, 2)
        app.write_bytes(wrong_type)
        self.write_provenance()
        self.assert_rejected("unexpected ELF type")

    def test_static_init_and_v2_node_budget_are_checked_before_publishing(self):
        init = self.root / "build/userspace/init"
        original = init.read_bytes()
        init.write_bytes((self.out / producer.PIE).read_bytes())
        self.assert_rejected("expected static ET_EXEC")
        init.write_bytes(original)
        stock = self.load()
        occupied = len(install_disk.system_nodes(stock.system_files, stock.system_directories))
        self.fixture.change_spec(lambda spec: spec["system_directories"].extend(
            f"/extra-{index}" for index in range(install_disk.DUNITFS_MAX_NODES - occupied)))
        self.assert_rejected("node limit")

    def test_existing_system_payload_budget_includes_every_addon_artifact(self):
        stock = self.load()
        combined = sum(map(len, stock.system_files.values())) + sum(
            (self.out / name).stat().st_size for name in producer.ARTIFACTS)
        with self.assertRaisesRegex(RuntimeError, "size bound"):
            installed_system.load_installed_system(self.root, combined - 1, native_c_v1=True)
        installed_system.load_installed_system(self.root, combined, native_c_v1=True)

    def test_cli_guards_and_no_overwrite_even_on_target_race(self):
        for disk_root, session_mode, extra in ((True, False, ()), (False, True, ()),
                                               (True, True, ("--profile", "dwm"))):
            with self.fixture.cli([FLAG, *extra], disk_root=disk_root, session=session_mode):
                with self.assertRaisesRegex(RuntimeError, "requires --profile minimal"):
                    install_disk.main()
        self.fixture.output.write_bytes(b"existing-old-image")
        with self.fixture.cli([FLAG]), self.assertRaisesRegex(RuntimeError, "new output path"):
            install_disk.main()
        self.assertEqual(self.fixture.output.read_bytes(), b"existing-old-image")
        self.fixture.output.unlink()
        real_link = os.link

        def race(staged, output, **kwargs):
            output.write_bytes(b"racing-new-image")
            real_link(staged, output, **kwargs)

        with self.fixture.cli([FLAG]), patch("install_disk.os.link", side_effect=race):
            with self.assertRaises(FileExistsError):
                install_disk.main()
        self.assertEqual(self.fixture.output.read_bytes(), b"racing-new-image")
        self.fixture.assert_clean_stage()


if __name__ == "__main__":
    unittest.main()
