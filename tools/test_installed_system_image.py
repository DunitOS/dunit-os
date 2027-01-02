#!/usr/bin/env python3
"""Fast, scratch-only host checks for the installed-session disk/ESP split."""

from contextlib import ExitStack, contextmanager, redirect_stdout
import hashlib
import io
import json
import os
from pathlib import Path
import struct
import subprocess
import tempfile
import unittest
import zlib
from unittest.mock import patch

import install_disk
from esp_fat32 import capture_gpt, fat32_geometry, verify_fat32_image, verify_stage3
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



# Sector values asserted independently of the installer layout constants.
EXPANDED_PARTS = {1: (2_048, 294_912), 2: (296_960, 327_680), 3: (624_640, 161_759)}
EXPANDED_FLAGS = ["--expanded-system-v1", "--system-fs-version", "3"]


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


def read_partition(path, index, parts=PARTS):
    start, size = parts[index]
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
                     Path("limine_minimal.conf"), Path("limine_minimal_live.conf"),
                     Path("manifests/installed-modules.txt")):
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
    def cli(self, flags=(), *, disk_root=True, session=True, profile="minimal",
            image_mib=192, parts=PARTS):
        args = ["install_disk.py", str(self.output), "--profile", profile,
                "--image-size-mib", str(image_mib), "--no-build", "--yes-i-know-this-erases-the-disk"]
        if disk_root:
            args += ["--disk-root"]
        if session:
            args += ["--installed-system-v1"]
        args += flags

        def partition(staged, enabled, *, expanded_system=False):
            self.assertTrue(enabled)
            self.assertEqual(expanded_system, "--expanded-system-v1" in flags)
            self.assertEqual(staged.stat().st_size, image_mib * 1024 * 1024)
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
            stack.enter_context(patch("install_disk.partition_ranges", return_value=parts))
            stack.enter_context(patch("install_disk.format_esp", return_value="fat-fixture"))
            stack.enter_context(patch("install_disk.capture_gpt"))
            stack.enter_context(patch("install_disk._verify_packaged_esp"))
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

    def stage_pbc_sources(self):
        self.write("build/userspace/pbc", static_elf("discovery"))
        self.write("build/pbc-private/pbc", static_elf("pbc"))
        for name in ("dunit-managed-root.v1", "pbc.toml"):
            path = Path("images/minimal/installed-pbc-v1") / name
            self.write(path, (ROOT / path).read_bytes())

    def test_installed_network_is_explicit_and_scoped(self):
        self.stage_pbc_sources()
        for path in ("images/minimal/installed-network-v1/dunit-network.v1",
                     "services/boot/netd.toml", "assets/network/defaults.toml"):
            self.write(path, (ROOT / path).read_bytes())
        self.write("build/userspace/netd", static_elf("netd"))
        limit = 32 * 1024 * 1024
        base = load_installed_system(self.root, limit, pbc_v1=True)
        net = load_installed_system(self.root, limit, pbc_v1=True, network_v1=True)
        self.assertEqual(net.executables - base.executables,
                         {"/system/libexec/netd"})
        self.assertEqual(set(net.system_files) - set(base.system_files), {
            "/system/libexec/netd", "/system/share/dunit-network.v1",
            "/system/boot-services/netd.toml", "/system/share/network/defaults.toml"})
        self.assertEqual(net.data_directories, base.data_directories)
        self.assertEqual(net.rescue_archive, base.rescue_archive)
        with self.assertRaisesRegex(RuntimeError, "requires protected PBC"):
            load_installed_system(self.root, limit, network_v1=True)
        self.write("services/boot/netd.toml", (ROOT / "services/boot/netd.toml").read_bytes().replace(b"net_device = 0", b"net_device = 1"))
        with self.assertRaisesRegex(RuntimeError, "invalid installed netd"):
            load_installed_system(self.root, limit, pbc_v1=True, network_v1=True)

    def test_fetch_on_request_is_explicit_and_does_not_change_grant(self):
        from pbc_network_fixture import POLICY
        self.stage_pbc_sources()
        for name in ("images/minimal/installed-network-v1/dunit-network.v1",
                     "images/minimal/installed-network-v1/pbc-fetcher.toml",
                     "services/boot/netd.toml", "assets/network/defaults.toml"):
            self.write(name, (ROOT / name).read_bytes())
        self.write("build/userspace/netd", static_elf("netd"))
        self.write("build/userspace/pbc_fetcher", static_elf("pbc_fetcher"))
        limit = 32 * 1024 * 1024
        with self.assertRaisesRegex(RuntimeError, "requires explicit HTTPS fixture"):
            load_installed_system(self.root, limit, pbc_v1=True, network_v1=True,
                                  fetch_on_request=True)
        self.write("fixture/pbc-fetch.v1", POLICY)
        self.write("fixture/roots.dcrt", b"DCRT-test-only")
        fixture = self.root / "fixture"
        automatic = load_installed_system(self.root, limit, pbc_v1=True, network_v1=True,
                                          fetch_fixture=fixture)
        requested = load_installed_system(self.root, limit, pbc_v1=True, network_v1=True,
                                          fetch_fixture=fixture, fetch_on_request=True)
        marker = "/system/boot-services/pbc-fetch-on-request.v1"
        self.assertNotIn(marker, automatic.system_files)
        self.assertEqual(requested.system_files[marker], b"DUNIT-PBC-FETCH-ON-REQUEST-V1\n")
        self.assertEqual({k:v for k,v in requested.system_files.items() if k != marker},
                         automatic.system_files)
        self.assertEqual(requested.executables, automatic.executables)
        self.assertEqual(requested.rescue_archive, automatic.rescue_archive)
        self.assertEqual(requested.data_directories, automatic.data_directories)

    def test_pbc_opt_in_scopes_system_data_and_rescue(self):
        self.stage_pbc_sources()
        base = load_installed_system(self.root, 32 * 1024 * 1024)
        with self.cli(["--installed-pbc-v1", "--data-fs-version", "3"]):
            self.assertEqual(install_disk.main(), 0)
        data, entries = read_partition(self.output, 3)
        system, files = read_partition(self.output, 2)
        self.assertEqual(data, b"DUNITFS3")
        self.assertEqual(system, b"DUNITFS2")
        self.assertEqual(entries, {p: (0o755, None) for p in ("/users", "/var", "/var/pbc", "/var/pbc-inbox")})
        self.assertEqual(files["/system/bin/pbc"], (0o755, static_elf("pbc")))
        self.assertEqual(files["/system/share/dunit-managed-root.v1"], (0o644,b"DUNIT-MANAGED-ROOT-V1\nvar/pbc\n"))
        self.assertEqual(files["/system/services/pbc.toml"], (0o644,(ROOT/"images/minimal/installed-pbc-v1/pbc.toml").read_bytes()))
        self.assertEqual(self.copy["::/boot/initrd.img"], base.rescue_archive)
        self.assert_clean_stage()

    def test_pbc_rejects_mixed_modes_and_untrusted_policy(self):
        for flags,session in (
            (["--installed-pbc-v1"],True),
            (["--installed-pbc-v1","--data-fs-version","3"],False),
            (["--installed-pbc-v1","--data-fs-version","3","--installed-dwm-v1"],True),
            (["--installed-pbc-v1","--data-fs-version","3","--installed-native-c-v1"],True),
            (["--installed-pbc-v1","--data-fs-version","3","--system-fs-version","3"],True),
        ):
            with self.subTest(flags=flags),self.cli(flags,session=session),self.assertRaisesRegex(RuntimeError,"--installed-pbc-v1"):
                install_disk.main()
        self.stage_pbc_sources()
        self.write("images/minimal/installed-pbc-v1/dunit-managed-root.v1",b"wrong")
        with self.cli(["--installed-pbc-v1","--data-fs-version","3"]),self.assertRaisesRegex(RuntimeError,"invalid installed PBC policy"):
            install_disk.main()
        self.assertFalse(self.output.exists())
        self.stage_pbc_sources()
        (self.root/"build/pbc-private/pbc").unlink()
        with self.cli(["--installed-pbc-v1","--data-fs-version","3"]),self.assertRaisesRegex(RuntimeError,"missing or invalid installed System artifact"):
            install_disk.main()
        self.assertFalse(self.output.exists())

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

    def test_expanded_system_keeps_ordinary_terminal_and_rescue_bytes(self):
        with self.cli(["--system-fs-version", "3"]):
            self.assertEqual(install_disk.main(), 0)
        base_tree = read_partition(self.output, 2)
        base_data = read_partition(self.output, 3)
        base_rescue = self.copy["::/boot/initrd.img"]
        base_menu = self.copy["::/boot/limine/limine.conf"]

        self.output = self.root / "expanded-384.img"
        with self.cli(EXPANDED_FLAGS, image_mib=384, parts=EXPANDED_PARTS), patch(
                "install_disk.load_installed_system", wraps=load_installed_system) as load:
            self.assertEqual(install_disk.main(), 0)
        load.assert_called_once_with(self.root, (327_680 - 1_186) * 512, native_c_v1=False, pbc_v1=False)
        self.assertEqual(self.output.stat().st_size, 384 * 1024 * 1024)
        self.assertEqual(read_partition(self.output, 2, EXPANDED_PARTS), base_tree)
        self.assertEqual(read_partition(self.output, 3, EXPANDED_PARTS), base_data)
        self.assertEqual((base_tree[0], base_data[0]), (b"DUNITFS3", b"DUNITFS2"))
        self.assertEqual(self.copy["::/boot/initrd.img"], base_rescue)
        self.assertEqual(self.copy["::/boot/limine/limine.conf"], base_menu)
        self.assertNotIn(b"dunit.root=dwm-v1", base_menu)
        self.assertEqual(set(read_archive(base_rescue)), {"/app/dsh", "/assets/exec-path"})
        with self.output.open("rb") as disk:
            disk.seek(EXPANDED_PARTS[2][0] * 512)
            header = disk.read(512)
            self.assertEqual(header, disk.read(512))
            self.assertEqual(struct.unpack_from("<Q", header, 80), (1_186,))
            disk.seek(EXPANDED_PARTS[3][0] * 512)
            self.assertEqual(disk.read(8), b"DUNITFS2")
        self.assert_clean_stage()

    def test_expanded_system_rejects_mixed_modes_and_exact_image_required(self):
        cases = [
            (["--expanded-system-v1"], {}),
            (EXPANDED_FLAGS, {"profile": "dwm"}),
            (EXPANDED_FLAGS, {"profile": "full"}),
            (EXPANDED_FLAGS, {"disk_root": False}),
            (EXPANDED_FLAGS, {"session": False}),
            (EXPANDED_FLAGS, {"image_mib": 383}),
            (EXPANDED_FLAGS, {"image_mib": 385}),
            ([*EXPANDED_FLAGS, "--data-fs-version", "3"], {}),
            ([*EXPANDED_FLAGS, "--installed-dwm-v1"], {}),
            ([*EXPANDED_FLAGS, "--installed-native-c-v1"], {}),
            ([*EXPANDED_FLAGS, "--config", "another.conf"], {}),
            ([*EXPANDED_FLAGS, "--initrd-overlay", "payload"], {}),
            ([*EXPANDED_FLAGS, "--esp-image-only"], {}),
        ]
        for flags, settings in cases:
            with self.subTest(flags=flags, settings=settings), self.cli(
                    flags, **({"image_mib": 384} | settings)), self.assertRaisesRegex(
                    RuntimeError, "--expanded-system-v1 requires"):
                install_disk.main()
            self.assertFalse(self.output.exists())
            self.assertIsNone(self.staged)

    def test_expanded_system_does_not_touch_existing_symlink_or_device_target(self):
        self.output.write_bytes(b"existing image")
        with self.cli(EXPANDED_FLAGS, image_mib=384), self.assertRaisesRegex(RuntimeError, "new output path"):
            install_disk.main()
        self.assertEqual(self.output.read_bytes(), b"existing image")
        victim = self.output
        self.output = self.root / "symlink.img"
        self.output.symlink_to(victim)
        with self.cli(EXPANDED_FLAGS, image_mib=384), self.assertRaisesRegex(RuntimeError, "named regular image"):
            install_disk.main()
        self.assertTrue(self.output.is_symlink())
        self.assertEqual(victim.read_bytes(), b"existing image")
        self.output = self.root / "device-name.img"
        with self.cli(EXPANDED_FLAGS, image_mib=384), patch(
                "install_disk.is_block_device", return_value=True), self.assertRaisesRegex(
                RuntimeError, "named regular image"):
            install_disk.main()
        self.assertFalse(self.output.exists())
        self.assertIsNone(self.staged)

    def test_expanded_system_binds_exact_sector_even_when_parted_would_align(self):
        with self.output.open("xb") as disk:
            disk.truncate(384 * 1024 * 1024)
        with patch("install_disk.run") as commands:
            install_disk.partition_disk(self.output, True, expanded_system=True)
        self.assertEqual(commands.call_args_list[-2].args[0][-2:], ["145MiB", "305MiB"])
        self.assertEqual(commands.call_args_list[-1].args[0][-2:], ["305MiB", "786398s"])
        install_disk.validate_installed_ranges(self.output, EXPANDED_PARTS, 2, expanded_system=True)
        for changed in (
                {1: (2048, 294911)}, {2: (296960, 65536)}, {3: (624639, 161760)},
                {3: (624640, 161758)}, {3: (624640, 161760)}, {4: (624641, 1)}):
            with self.subTest(changed=changed), self.assertRaisesRegex(RuntimeError, "unexpected GPT"):
                install_disk.validate_installed_ranges(self.output, EXPANDED_PARTS | changed, 2,
                                                        expanded_system=True)
        with self.assertRaisesRegex(RuntimeError, "requires Data v2"):
            install_disk.validate_installed_ranges(self.output, EXPANDED_PARTS, 3, expanded_system=True)
        with patch("install_disk.run") as commands:
            install_disk.partition_disk(self.output, True)
        self.assertEqual(commands.call_args_list[-2].args[0][-2:], ["145MiB", "177MiB"])
        self.assertEqual(commands.call_args_list[-1].args[0][-2:], ["177MiB", "100%"])

    def test_wrong_expanded_partition_range_aborts_before_formatter(self):
        with self.cli(EXPANDED_FLAGS, image_mib=384, parts=EXPANDED_PARTS | {3: (624640, 161758)}), patch(
                "install_disk.format_esp") as format_esp, patch("install_disk.format_dunitfs") as format_fs:
            with self.assertRaisesRegex(RuntimeError, "unexpected GPT"):
                install_disk.main()
        format_esp.assert_not_called()
        format_fs.assert_not_called()
        self.assertFalse(self.output.exists())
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


    def test_fresh_direct_image_verification_failure_and_publication_race(self):
        def make_case(result=None, racing=False, existing=False):
            def build(staged, *_args, **kwargs):
                self.assertEqual(kwargs.get("verify_regular_esp", False), not existing)
                if existing:
                    self.assertEqual(staged, self.output)
                else:
                    self.assertNotEqual(staged, self.output)
                    self.assertFalse(self.output.exists())
                    self.assertEqual(staged.parent.parent, self.output.parent)
                self.assertTrue(staged.is_file())
                with staged.open("r+b") as image:
                    image.write(b"completed candidate")
                if racing:
                    self.output.write_bytes(b"not ours")
                if result:
                    raise result
            return build

        with self.cli(disk_root=False, session=False), patch("install_disk.build_initrd", return_value=self.root / "archive"), patch(
                "install_disk.build_full_disk", side_effect=make_case(RuntimeError("ESP rejected"))):
            with self.assertRaisesRegex(RuntimeError, "ESP rejected"):
                install_disk.main()
        self.assertFalse(self.output.exists())
        self.assertEqual(list(self.root.glob(".dunit-image-*")), [])
        with self.cli(disk_root=False, session=False), patch("install_disk.build_initrd", return_value=self.root / "archive"), patch(
                "install_disk.build_full_disk", side_effect=make_case(racing=True)):
            with self.assertRaises(FileExistsError):
                install_disk.main()
        self.assertEqual(self.output.read_bytes(), b"not ours")
        self.assertEqual(list(self.root.glob(".dunit-image-*")), [])
        with self.cli(disk_root=False, session=False), patch("install_disk.build_initrd", return_value=self.root / "archive"), patch(
                "install_disk.build_full_disk", side_effect=make_case(existing=True)):
            self.assertEqual(install_disk.main(), 0)
        self.assertEqual(self.output.read_bytes()[:19], b"completed candidate")

    def test_fresh_standalone_verification_failure_retry_and_no_clobber(self):
        out = self.root / "installer-esp.img"
        bios = self.root / "installer-bios.bin"
        header = bytes(510) + b"\x55\xaa" + b"payload"
        self.write("limine/limine-bios-hdd.h", ",".join(hex(x).replace("0x", "0x0") if x < 16 else hex(x)
                                                         for x in header).encode("ascii"))
        cfg = self.root / "limine_minimal.conf"
        with patch("install_disk._make_fat32") as mkfs, patch("install_disk.copy_boot_files"), patch(
                "install_disk._verify_packaged_esp", side_effect=RuntimeError("stage3 read-back differs")):
            with self.assertRaisesRegex(RuntimeError, "stage3 read-back differs"):
                install_disk.build_esp_image(out, self.root, cfg, "minimal")
        self.assertTrue(mkfs.call_args.kwargs["verify_regular_esp"])
        self.assertFalse(out.exists())
        self.assertFalse(bios.exists())
        self.assertEqual(list(self.root.glob(".dunit-esp-*")), [])

        def create_racing_target(*_args):
            self.assertFalse(out.exists())
            out.write_bytes(b"concurrent ESP")
        bios.write_bytes(header)
        bios_inode = bios.stat().st_ino
        with patch("install_disk._make_fat32") as mkfs, patch("install_disk.copy_boot_files"), patch(
                "install_disk._verify_packaged_esp", side_effect=create_racing_target):
            with self.assertRaises(FileExistsError):
                install_disk.build_esp_image(out, self.root, cfg, "minimal")
        self.assertTrue(mkfs.call_args.kwargs["verify_regular_esp"])
        self.assertEqual(out.read_bytes(), b"concurrent ESP")
        self.assertEqual(bios.read_bytes(), header)
        self.assertEqual(bios.stat().st_ino, bios_inode)
        self.assertEqual(list(self.root.glob(".dunit-esp-*")), [])
        with patch("install_disk._make_fat32") as mkfs, patch("install_disk.copy_boot_files"), patch(
                "install_disk._verify_packaged_esp", side_effect=AssertionError("existing path must be legacy")):
            install_disk.build_esp_image(out, self.root, cfg, "minimal")
        self.assertFalse(mkfs.call_args.kwargs["verify_regular_esp"])

    def test_fresh_standalone_sidecar_failure_mismatch_and_identical_reuse(self):
        out = self.root / "fresh-esp.img"
        bios = self.root / "installer-bios.bin"
        header = bytes(510) + b"\x55\xaa" + b"vendor companion"
        self.write("limine/limine-bios-hdd.h", ",".join(f"0x{x:02x}" for x in header).encode("ascii"))
        cfg = self.root / "limine_minimal.conf"

        def build():
            with patch("install_disk._make_fat32"), patch("install_disk.copy_boot_files"), patch(
                    "install_disk._verify_packaged_esp"):
                install_disk.build_esp_image(out, self.root, cfg, "minimal")

        with patch("install_disk.os.link", side_effect=OSError("late companion link failure")) as link:
            with self.assertRaisesRegex(OSError, "late companion link failure"):
                build()
        self.assertEqual(link.call_count, 1)
        self.assertEqual(link.call_args.args[1], bios)
        self.assertFalse(out.exists())
        self.assertFalse(bios.exists())
        self.assertEqual(list(self.root.glob(".dunit-esp-*")), [])

        real_link = os.link
        def race_sidecar(staged, target, **kwargs):
            self.assertEqual(target, bios)
            bios.write_bytes(b"external inode wins")
            return real_link(staged, target, **kwargs)
        with patch("install_disk.os.link", side_effect=race_sidecar):
            with self.assertRaisesRegex(RuntimeError, "companion differs"):
                build()
        self.assertFalse(out.exists())
        self.assertEqual(bios.read_bytes(), b"external inode wins")
        original = bios.stat()
        with self.assertRaisesRegex(RuntimeError, "companion differs"):
            build()
        self.assertFalse(out.exists())
        self.assertEqual(bios.read_bytes(), b"external inode wins")
        self.assertEqual(bios.stat().st_ino, original.st_ino)

        bios.unlink()  # Synthetic test file inside this test's private directory.
        target = self.write("different.txt", header)
        bios.symlink_to(target)
        with self.assertRaisesRegex(RuntimeError, "cannot verify existing installer BIOS companion"):
            build()
        self.assertTrue(bios.is_symlink())
        self.assertFalse(out.exists())
        self.assertEqual(target.read_bytes(), header)
        bios.unlink()
        bios.mkdir()
        with self.assertRaisesRegex(RuntimeError, "invalid standalone BIOS payload destination"):
            build()
        self.assertFalse(out.exists())
        self.assertTrue(bios.is_dir())
        bios.rmdir()

        bios.write_bytes(header)
        original = bios.stat()
        build()
        self.assertTrue(out.is_file())
        self.assertEqual(bios.stat().st_ino, original.st_ino)
        self.assertEqual(bios.stat().st_mtime_ns, original.st_mtime_ns)
        self.assertEqual(bios.read_bytes(), header)
        self.assertEqual(list(self.root.glob(".dunit-esp-*")), [])


class FreshEspFat32Test(unittest.TestCase):
    @staticmethod
    def bpb(*, spc=1, total=66_583, sectors_per_fat=513, root=2, track=63):
        data = bytearray(512)
        struct.pack_into("<HBHB", data, 11, 512, spc, 32, 2)
        struct.pack_into("<H", data, 24, track)
        struct.pack_into("<II", data, 32, total, sectors_per_fat)
        struct.pack_into("<I", data, 44, root)
        struct.pack_into("<H", data, 50, 6)
        data[82:90] = b"FAT32   "
        data[510:512] = b"\x55\xaa"
        return data

    def test_derived_cluster_threshold_and_actual_old_mislabeled_bpb(self):
        edge = self.bpb()
        self.assertEqual(fat32_geometry(edge, 0, 66_583, 1).data_clusters, 65_525)
        with self.assertRaisesRegex(RuntimeError, "65524 clusters"):
            fat32_geometry(self.bpb(total=66_582), 0, 66_582, 1)
        old = self.bpb(spc=8, total=294_903, sectors_per_fat=288)
        with self.assertRaisesRegex(RuntimeError, "36786 clusters"):
            fat32_geometry(old, 2048, 294_912, 1)

    def test_track_alignment_slack_accepted_but_never_out_of_partition(self):
        good = self.bpb(total=294_903, sectors_per_fat=2304)
        self.assertEqual(fat32_geometry(good, 2048, 294_912, 1).total_sectors, 294_903)
        self.assertGreater(fat32_geometry(good, 2048, 294_912, 1).data_clusters, 65_525)
        for total, span in ((294_913, 294_912), (294_902, 294_912), (294_840, 294_912)):
            with self.subTest(total=total), self.assertRaisesRegex(RuntimeError, "bounds"):
                fat32_geometry(self.bpb(total=total, sectors_per_fat=2304), 2048, span, 1)

    def test_reject_bad_root_bad_fat_capacity_label_and_nonmirrored_mode(self):
        for raw in (self.bpb(root=67_000), self.bpb(sectors_per_fat=30)):
            with self.assertRaisesRegex(RuntimeError, "capacity or root"):
                fat32_geometry(raw, 0, 66_583, 1)
        for offset, raw_byte in ((82,b"X"), (40,b"\x80"), (50,b"\x00"), (510,b"X")):
            raw = self.bpb(); raw[offset:offset+1] = raw_byte
            with self.subTest(offset=offset), self.assertRaises(RuntimeError):
                fat32_geometry(raw, 0, 66_583, 1)

    def test_real_file_readback_rejects_mirror_backup_and_unallocated_root(self):
        with tempfile.TemporaryDirectory() as work:
            image = Path(work) / "fat.img"
            boot = self.bpb()
            with image.open('xb') as data:
                data.truncate(66_583 * 512)
            with image.open('r+b') as data:
                for at in (0, 6 * 512):
                    data.seek(at); data.write(boot)
                for at in (32, 32 + 513):
                    data.seek(at * 512 + 8); data.write(b"\xff\xff\xff\x0f")
            self.assertEqual(verify_fat32_image(image, 0, 66_583, 1).root_cluster, 2)
            self.assertRaises(RuntimeError, verify_fat32_image, image, 0, 66_584, 1)
            cases = ((6 * 512 + 24, b"\x3c", "backup BPB"), ((32+513)*512+10, b"\x00", "copies differ"))
            for at, overwrite, err in cases:
                with image.open('r+b') as data:
                    data.seek(at); saved = data.read(1); data.seek(at); data.write(overwrite)
                with self.assertRaisesRegex(RuntimeError, err):
                    verify_fat32_image(image, 0, 66_583, 1)
                with image.open('r+b') as data:
                    data.seek(at); data.write(saved)
            with image.open('r+b') as data:
                for at in (32,32+513):
                    data.seek(at * 512 + 8); data.write(bytes(4))
            with self.assertRaisesRegex(RuntimeError, "not allocated"):
                verify_fat32_image(image, 0, 66_583, 1)

    def test_exact_stage3_path_hash_wrong_bytes_and_lookup_failure(self):
        with tempfile.TemporaryDirectory() as work:
            expected = Path(work) / "limine-bios.sys"; expected.write_bytes(b"vendor stage3")
            with patch('esp_fat32.subprocess.run', return_value=subprocess.CompletedProcess([],0,b'vendor stage3')) as run:
                self.assertEqual(verify_stage3('fixture@@1048576',expected), hashlib.sha256(b'vendor stage3').hexdigest())
                self.assertEqual(run.call_args.args[0],['mcopy','-i','fixture@@1048576','::/boot/limine/limine-bios.sys','-'])
            with patch('esp_fat32.subprocess.run', return_value=subprocess.CompletedProcess([],0,b'other-loader!')):
                with self.assertRaisesRegex(RuntimeError, "read-back differs"):
                    verify_stage3('fixture@@1048576', expected)
            with patch('esp_fat32.subprocess.run', side_effect=subprocess.CalledProcessError(1,['mcopy'])):
                with self.assertRaisesRegex(RuntimeError, "cannot read Limine"):
                    verify_stage3('fixture@@1048576', expected)

    def test_gpt_raw_guards_and_bootloader_empty_table_compaction(self):
        with tempfile.TemporaryDirectory() as work:
            image=Path(work)/'gpt.img'
            def write(entries):
                layout=bytearray(256*512); layout[510:512]=b'\x55\xaa'
                table=bytearray(entries*128)
                table[:16]=bytes.fromhex('28732ac11ff8d211ba4b00a0c93ec93b')
                table[16:32]=b'e'*16; struct.pack_into('<QQ',table,32,34,63)
                table[128:144]=b'T'*16; table[144:160]=b's'*16
                struct.pack_into('<QQ',table,160,64,100)
                for own,other,start in ((1,255,2),(255,1,223)):
                    at=own*512; struct.pack_into('<8sIIIIQQQQ16sQIII',layout,at,b'EFI PART',65536,92,0,0,
                                                 own,other,34,222,b'G'*16,start,entries,128,zlib.crc32(table))
                    struct.pack_into('<I',layout,at+16,zlib.crc32(layout[at:at+92]))
                    layout[start*512:start*512+len(table)]=table
                image.write_bytes(layout)
            parts={1:(34,30),2:(64,37)}
            write(128); earlier=capture_gpt(image,parts)
            write(44); later=capture_gpt(image,parts)
            self.assertNotEqual(earlier.protected,later.protected)
            self.assertEqual(earlier.identity,later.identity)
            with image.open('r+b') as data:
                data.seek(223*512+2); data.write(b"X")
            with self.assertRaisesRegex(RuntimeError,"CRC"):
                capture_gpt(image,parts)

    def test_fresh_mkfs_arguments_match_both_supported_distinct_paths(self):
        with tempfile.TemporaryDirectory() as work:
            image=Path(work)/'fixture.img'
            with image.open('xb') as data: data.truncate(145*1024**2)
            with patch('install_disk.run') as run, patch('install_disk.verify_fat32_image') as verify:
                install_disk.format_esp(image,2048,294_912,verify_regular_esp=True)
                whole=run.call_args.args[0]
                self.assertEqual(whole[1:6],['-F','32','-s','1','-n'])
                self.assertIn('--offset=2048',whole)
                verify.assert_called_once_with(image,2048,294_912,1)
                install_disk._make_fat32(image,0,131_072,verify_regular_esp=True)
                self.assertEqual(run.call_args.args[0][1:6],whole[1:6])
                self.assertFalse(any(flag.startswith('--offset') for flag in run.call_args.args[0]))
                verify.assert_called_with(image,0,131_072,1)
                install_disk.format_esp(image,2048,294_912)
                self.assertNotIn('-s',run.call_args.args[0])
                self.assertEqual(verify.call_count,2)
                with self.assertRaisesRegex(RuntimeError, "unexpected ESP geometry"):
                    install_disk.format_esp(image,2048,131_072,verify_regular_esp=True)
                symlink=Path(work)/'symlink.img'; symlink.symlink_to(image)
                with self.assertRaisesRegex(RuntimeError, "new regular"):
                    install_disk.format_esp(symlink,2048,294_912,verify_regular_esp=True)


if __name__ == "__main__":
    unittest.main()
