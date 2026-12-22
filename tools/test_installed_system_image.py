#!/usr/bin/env python3
"""Fast, scratch-only host checks for the installed-session disk/ESP split."""

from contextlib import ExitStack, contextmanager, redirect_stdout
import hashlib
import io
import json
import os
from pathlib import Path
import struct
import tempfile
import unittest
from unittest.mock import patch

import install_disk
from installed_system import MANIFEST, _DWM_DATA, _DWM_PROGRAMS, load_compact_dwm, load_installed_system
from check_image_profile import read_archive


ROOT = Path(__file__).resolve().parents[1]
PARTS = {1: (2048, 294912), 2: (296960, 65536), 3: (362496, 30687)}
PROGRAMS = {
    "/system/bin/init": "init",
    "/system/bin/dsh": "dsh",
    "/system/bin/fsck_dunit": "fsck_dunit",
    "/apps/calc/bin/calc": "calc",
    "/apps/dufetch/bin/dufetch": "dufetch",
}


def static_elf(name):
    """Minimal checkable static ELF, never executed by these tests."""
    marker = b"\xc3" + name.encode()
    size = 64 + 56 * 2 + len(marker)
    base = 0x400000
    return (b"\x7fELF\x02\x01\x01" + bytes(9)
            + struct.pack("<HHIQQQIHHHHHH", 2, 62, 1, base + 176, 64, 0,
                          0, 64, 56, 2, 0, 0, 0)
            + struct.pack("<II6Q", 1, 5, 0, base, 0, size, size, 4096)
            + struct.pack("<II6Q", 0x6474e551, 6, 0, 0, 0, 0, 0, 16)
            + marker)


def read_partition(path, index):
    start, size = PARTS[index]
    with path.open("rb") as stream:
        stream.seek(start * 512)
        header = stream.read(512)
        assert struct.unpack_from("<Q", header, 16) == (size,)
        rows, _, bitmap = struct.unpack_from("<III", header, 36)
        stream.seek((start + 2 + bitmap) * 512)
        table = stream.read(rows * 256)
        tree = {}
        for at in range(0, len(table), 256):
            row = table[at:at + 256]
            if not row[0]:
                continue
            path_len, = struct.unpack_from("<H", row, 128)
            name = "/" + row[132:132 + path_len].decode()
            mode, = struct.unpack_from("<H", row, 2)
            payload = None
            if row[1] == 1:
                length, = struct.unpack_from("<Q", row, 8)
                extent, blocks = struct.unpack_from("<QQ", row, 32)
                assert length <= blocks * 512
                stream.seek((start + extent) * 512)
                payload = stream.read(length)
            assert name not in tree
            tree[name] = (mode, payload)
        return header[:8], tree


class InstalledSystemImageTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(prefix="dunit-session-image-")
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.output = self.root / "installed.img"
        self.copy = {}
        self.staged = None
        for path in (MANIFEST, MANIFEST.with_suffix("") / "dunit-layout.v1",
                     MANIFEST.with_suffix("") / "terminal.toml", Path("assets/exec-path"),
                     Path("limine_minimal.conf"), Path("manifests/installed-modules.txt")):
            self.write(path, (ROOT / path).read_bytes())
        for name in PROGRAMS.values():
            self.write(f"build/userspace/{name}", static_elf(name))
        self.write("build/userspace/unselected", static_elf("must-not-ship"))
        self.write("build/kernel.elf", b"fixture kernel")
        self.write("build/initrd.img", b"legacy archive has init and is never the new rescue")
        for file in ("BOOTX64.EFI", "limine-bios.sys", "limine"):
            self.write("limine/" + file, b"fixture " + file.encode())

    def write(self, name, data):
        file = self.root / name
        file.parent.mkdir(parents=True, exist_ok=True)
        file.write_bytes(data)
        return file

    def change_spec(self, edit):
        spec = json.loads((self.root / MANIFEST).read_bytes())
        edit(spec)
        self.write(MANIFEST, json.dumps(spec).encode())

    def capture_tool(self, args, **_kwargs):
        if args[0] == "mcopy":
            self.copy[args[-1]] = Path(args[-2]).read_bytes()

    @contextmanager
    def cli(self, flags=(), *, disk_root=True, session=True):
        args = ["install_disk.py", str(self.output), "--profile", "minimal",
                "--image-size-mib", "192", "--no-build", "--yes-i-know-this-erases-the-disk"]
        if disk_root:
            args += ["--disk-root"]
        if session:
            args += ["--installed-system-v1"]
        args += flags

        def partition(staged, enabled):
            self.assertTrue(enabled)
            self.assertFalse(self.output.exists())
            self.assertEqual(staged.parent.parent, self.output.parent)
            self.staged = staged

        with ExitStack() as stack:
            stack.enter_context(patch("sys.argv", args))
            stack.enter_context(patch("install_disk.__file__", str(self.root / "tools/install_disk.py")))
            stack.enter_context(redirect_stdout(io.StringIO()))
            for method in ("require_tools", "set_partition_type_guid"):
                stack.enter_context(patch("install_disk." + method))
            stack.enter_context(patch("install_disk.partition_disk", side_effect=partition))
            stack.enter_context(patch("install_disk.partition_ranges", return_value=PARTS))
            stack.enter_context(patch("install_disk.format_esp", return_value="fat-fixture"))
            stack.enter_context(patch("install_disk.run", side_effect=self.capture_tool))
            stack.enter_context(patch("install_disk.build_initrd", side_effect=AssertionError("full archive build")))
            yield

    def assert_clean_stage(self):
        self.assertEqual(list(self.root.glob(".dunit-root-*")), [])
        if self.staged is not None:
            self.assertFalse(self.staged.exists())

    def stage_compact_sources(self):
        for source in _DWM_PROGRAMS.values():
            self.write(source, static_elf(Path(source).name))
        for source in _DWM_DATA.values():
            self.write(source, (ROOT / source).read_bytes())

    def test_compact_opt_in_keeps_exact_rescue_and_v2_geometry(self):
        self.stage_compact_sources()
        base = load_installed_system(self.root, 32 * 1024 * 1024)
        with self.cli():
            self.assertEqual(install_disk.main(), 0)
        baseline_config = self.copy["::/boot/limine/limine.conf"].decode()
        self.output = self.root / "compact.img"
        with self.cli(["--installed-dwm-v1"]):
            self.assertEqual(install_disk.main(), 0)
        version, system = read_partition(self.output, 2)
        self.assertEqual(version, b"DUNITFS2")
        self.assertEqual(read_partition(self.output, 3),
                         (b"DUNITFS2", {"/users": (0o755, None), "/var": (0o755, None)}))
        self.assertEqual(self.copy["::/boot/initrd.img"], base.rescue_archive)
        config = self.copy["::/boot/limine/limine.conf"].decode()
        self.assertEqual(config[config.index("/Dunit Minimal - Installed\n"):],
                         baseline_config[baseline_config.index("/Dunit Minimal - Installed\n"):])
        self.assertEqual([line.strip() for line in config.splitlines() if line.strip().startswith("cmdline:")], [
            "cmdline: mode=terminal dunit.root=dwm-v1",
            "cmdline: mode=terminal dunit.root=session-v1",
            "cmdline: mode=terminal dunit.root=recovery",
        ])
        self.assertEqual({name for name, (_, data) in system.items() if data is not None},
                         set(base.system_files) | _DWM_PROGRAMS.keys() | _DWM_DATA.keys())
        self.assertFalse({"/app", "/assets", "/system/boot-services", "/system/libexec"} & system.keys())
        for path, source in _DWM_PROGRAMS.items():
            self.assertEqual(system[path], (0o755, static_elf(Path(source).name)))
        for path, source in _DWM_DATA.items():
            self.assertEqual(system[path], (0o644, (ROOT / source).read_bytes()))
        self.assertLessEqual(len(system), 64)
        self.assert_clean_stage()

    def test_compact_rejects_mixed_modes_and_unbound_or_missing_payload(self):
        for options, session in (
            (["--installed-dwm-v1"], False),
            (["--installed-dwm-v1", "--system-fs-version", "3"], True),
            (["--installed-dwm-v1", "--data-fs-version", "3"], True),
            (["--installed-dwm-v1", "--installed-native-c-v1"], True),
        ):
            with self.subTest(options=options, session=session), self.cli(options, session=session), self.assertRaisesRegex(
                    RuntimeError, "compact|--installed-dwm-v1"):
                install_disk.main()
        self.stage_compact_sources()
        self.write(_DWM_DATA["/system/share/dunit-dwm.v1"], b"replacement marker")
        with self.cli(["--installed-dwm-v1"]), self.assertRaisesRegex(RuntimeError, "layout marker"):
            install_disk.main()
        self.assertFalse(self.output.exists())
        self.assertIsNone(self.staged)
        self.stage_compact_sources()
        (self.root / _DWM_PROGRAMS["/system/bin/gui_server"]).unlink()
        with self.cli(["--installed-dwm-v1"]), self.assertRaisesRegex(RuntimeError, "gui_server"):
            install_disk.main()
        self.assertFalse(self.output.exists())
        with self.assertRaisesRegex(RuntimeError, "size bound"):
            load_compact_dwm(self.root, 1)
        self.assert_clean_stage()

    def test_explicit_build_separates_system_data_and_rescue(self):
        for version in (2, 3):
            with self.subTest(data_version=version):
                self.output = self.root / f"installed-v{version}.img"
                flags = ["--data-fs-version", "3"] if version == 3 else []
                with self.cli(flags):
                    self.assertEqual(install_disk.main(), 0)
                data, data_tree = read_partition(self.output, 3)
                system, system_tree = read_partition(self.output, 2)
                self.assertEqual(system, b"DUNITFS2")
                self.assertEqual(data, f"DUNITFS{version}".encode())
                self.assertEqual(data_tree, {"/users": (0o755, None), "/var": (0o755, None)})
                for path, name in PROGRAMS.items():
                    self.assertEqual(system_tree[path], (0o755, static_elf(name)))
                for path in ("/dev", "/devices", "/persist", "/run", "/system/lib",
                             "/tmp", "/users", "/var"):
                    self.assertEqual(system_tree[path], (0o755, None))
                self.assertEqual(system_tree["/system/share/dunit-layout.v1"],
                                 (0o644, b"DUNIT-LAYOUT-V1\n"))
                manifest = b'name = "terminal"\nexec = "/system/bin/dsh"\nrestart = "on-failure"\n'
                self.assertEqual(system_tree["/system/services/terminal.toml"], (0o644, manifest))
                self.assertEqual({name for name, (_, data) in system_tree.items() if data is not None},
                                 set(PROGRAMS) | {"/system/share/dunit-layout.v1",
                                                  "/system/services/terminal.toml"})
                self.assertFalse({"/app", "/assets", "/proc"} & set(system_tree))
                rescue = self.copy["::/boot/initrd.img"]
                self.assertEqual(read_archive(rescue), {"/app/dsh": static_elf("dsh"),
                                                        "/assets/exec-path": b"/system/bin:/app\n"})
                for non_rescue in ("init", "calc", "dufetch", "fsck_dunit"):
                    self.assertNotIn(static_elf(non_rescue), rescue)
                self.assertEqual((self.root / "build/initrd.img").read_bytes(),
                                 b"legacy archive has init and is never the new rescue")
                cfg = self.copy["::/boot/limine/limine.conf"].decode()
                tokens = [line.strip() for line in cfg.splitlines() if "cmdline:" in line]
                self.assertEqual(tokens, ["cmdline: mode=terminal dunit.root=session-v1",
                                          "cmdline: mode=terminal dunit.root=recovery"])
                self.assertEqual(cfg.count("module_path: boot():/boot/initrd.img"), 2)
                self.assertNotIn("installer-esp.img", cfg)
                self.assertNotIn("installer-bios.bin", cfg)
                self.assert_clean_stage()

    def test_opt_in_v3_system_formats_a_larger_read_only_inventory(self):
        extra = {}
        for i in range(70):
            target = f"/system/share/checkpoint/asset-{i:03}.txt"
            source = MANIFEST.with_suffix("") / f"asset-{i:03}.txt"
            content = f"immutable System v3 asset {i:03}\n".encode()
            self.write(source, content)
            extra[target] = (str(source), content)
        self.change_spec(lambda data: data["system_data"].update(
            {target: source for target, (source, _) in extra.items()}))
        with self.cli(), self.assertRaisesRegex(RuntimeError, "node limit"):
            install_disk.main()
        self.assertIsNone(self.staged)
        self.assertFalse(self.output.exists())
        with self.cli(["--system-fs-version", "3"]):
            self.assertEqual(install_disk.main(), 0)
        system, tree = read_partition(self.output, 2)
        self.assertEqual(system, b"DUNITFS3")
        self.assertEqual(read_partition(self.output, 3)[0], b"DUNITFS2")
        self.assertGreater(len(tree), 64)
        self.assertEqual(tree["/system/share/checkpoint"], (0o755, None))
        self.assertEqual({name: tree[name] for name in extra},
                         {name: (0o644, content) for name, (_, content) in extra.items()})
        with self.output.open("rb") as disk:
            disk.seek(PARTS[2][0] * 512)
            primary, mirror = disk.read(512), disk.read(512)
        self.assertEqual(primary, mirror)
        self.assertEqual(struct.unpack_from("<QII", primary, 24), (1, 0, 1024))
        rescue = read_archive(self.copy["::/boot/initrd.img"])
        self.assertEqual(set(rescue), {"/app/dsh", "/assets/exec-path"})
        self.assert_clean_stage()

    def test_system_v3_does_not_change_legacy_or_existing_images(self):
        with self.cli(["--system-fs-version", "3"], session=False), self.assertRaisesRegex(
                RuntimeError, r"--system-fs-version 3 requires .*--installed-system-v1"):
            install_disk.main()
        self.assertIsNone(self.staged)
        self.output.write_bytes(b"existing image")
        with self.cli(["--system-fs-version", "3"]), self.assertRaisesRegex(RuntimeError, "new output path"):
            install_disk.main()
        self.assertEqual(self.output.read_bytes(), b"existing image")
        self.assertIsNone(self.staged)

    def test_no_flag_keeps_legacy_configs_and_archive_bytes(self):
        for disk_root, expected in (
            (False, "eed2e2d04ab879db1965de234118273ba70b613d790325653990a75e97443e73"),
            (True, "c0f2c796a9852336888745972004fceda9ef01f507741820ba4d2bd30e57e925"),
        ):
            with self.subTest(disk_root=disk_root), patch("install_disk.run", side_effect=self.capture_tool):
                install_disk.copy_boot_files(self.root, "fat-fixture", self.root / "limine_minimal.conf",
                                             "minimal", disk_root)
                cfg = self.copy["::/boot/limine/limine.conf"]
                self.assertEqual(hashlib.sha256(cfg).hexdigest(), expected)
                self.assertEqual(self.copy["::/boot/initrd.img"],
                                 (self.root / "build/initrd.img").read_bytes())

    def test_artifacts_are_explicit_static_bounded_and_required(self):
        init = self.root / "build/userspace/init"
        init.unlink()
        with self.cli(), self.assertRaisesRegex(RuntimeError, r"artifact: build/userspace/init"):
            install_disk.main()
        self.assertFalse(self.output.exists())
        self.assertIsNone(self.staged)
        dynamic = bytearray(static_elf("dynamic"))
        struct.pack_into("<H", dynamic, 16, 3)
        init.write_bytes(dynamic)
        with self.assertRaisesRegex(RuntimeError, "expected static ET_EXEC"):
            load_installed_system(self.root, 32 * 1024**2)
        init.write_bytes(static_elf("init"))
        with self.assertRaisesRegex(RuntimeError, "size bound"):
            load_installed_system(self.root, 100)
        self.assertFalse(self.output.exists())

    def test_uncanonical_manifest_paths_and_node_overflow_fail_before_staging(self):
        manifest = (self.root / MANIFEST).read_bytes()
        for directories, error in ((["/users/../elsewhere"], "invalid System path"),
                                   ([f"/dir{i:02}" for i in range(64)], "node limit")):
            self.write(MANIFEST, manifest)
            self.change_spec(lambda data: data["system_directories"].extend(directories))
            with self.subTest(error=error), self.cli(), self.assertRaisesRegex(RuntimeError, error):
                install_disk.main()
            self.assertFalse(self.output.exists())
            self.assertIsNone(self.staged)
        self.assert_clean_stage()

    def test_never_accepts_extra_rescue_authority(self):
        self.change_spec(lambda data: data["rescue_files"].update({"/app/init": "build/userspace/init"}))
        with self.cli(), self.assertRaisesRegex(RuntimeError, "rescue layout"):
            install_disk.main()
        self.assertFalse(self.output.exists())
        self.assertIsNone(self.staged)

    def test_invalid_cli_or_existing_target_is_rejected(self):
        with self.cli(disk_root=False), self.assertRaisesRegex(RuntimeError, "requires --disk-root"):
            install_disk.main()
        with self.cli(["--esp-image-only"]), self.assertRaisesRegex(RuntimeError, "stock Minimal"):
            install_disk.main()
        self.output.write_bytes(b"existing")
        with self.cli(), self.assertRaisesRegex(RuntimeError, "new output path"):
            install_disk.main()
        self.assertEqual(self.output.read_bytes(), b"existing")
        self.assertIsNone(self.staged)

    def test_failed_flush_and_target_race_do_not_publish_payload(self):
        with self.cli(), patch("install_disk.os.fsync", side_effect=OSError("flush failure")):
            with self.assertRaisesRegex(OSError, "flush failure"):
                install_disk.main()
        self.assertFalse(self.output.exists())
        self.assert_clean_stage()
        link = os.link

        def race(staged, target, **kwargs):
            target.write_bytes(b"other writer")
            link(staged, target, **kwargs)

        with self.cli(), patch("install_disk.os.link", side_effect=race):
            with self.assertRaises(FileExistsError):
                install_disk.main()
        self.assertEqual(self.output.read_bytes(), b"other writer")
        self.assert_clean_stage()


if __name__ == "__main__":
    unittest.main()
