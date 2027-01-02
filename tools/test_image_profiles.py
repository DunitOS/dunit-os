#!/usr/bin/env python3
"""Host regressions for profile selection and the unchanged DUNITRD1 archive."""
import argparse
import json
from pathlib import Path
import tempfile
import subprocess
import struct
import unittest
from image_profile import load_profile
from pack_initrd import collect, pack
from check_image_profile import LIBC_SO, MUSL_INTERPRETER, read_archive, verify_entries


class ImageProfiles(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.args = argparse.Namespace(profile="minimal", userspace_dir=self.root / "apps",
            assets_dir=self.root / "assets", services_dir=self.root / "services",
            config="limine_minimal.conf", exclude=[], sysroot_dir=self.root / "sysroot",
            tcc_dir=None, tcc_bin=None, lua_bin=None, luac_bin=None, lua_dir=None,
            lua_config=None, lua_build_rsp=None)
        for path, data in {
            "assets/exec-path": b"/system/bin:/app\n",
            "assets/network/defaults.toml": b"[dns]\n",
            "assets/dwm/default.toml": b"desktop", "assets/dwm/session.toml": b"session",
            "assets/dwm/test.toml": b"test desktop", "assets/fonts/font.ttf": b"font",
            "assets/images/demo.gif": b"large demo",
            "services/gui-server.toml": b'exec = "/app/gui_server"\n',
            "services/boot/netd.toml": b'exec = "/system/libexec/netd"\nnet_device = 0\n',
            "services/boot/live-welcome.policy": b'name = "live-welcome"\nexec = "/system/libexec/gui_welcome"\n',
            "services/test/probe.toml": b"probe", "sysroot/include/header.h": b"header", "sysroot/lib/libdunit_ui.a": b"Rust SDK archive",
            "sysroot/lib/libdunit_posix_sockets.a": b"POSIX socket archive",
        }.items():
            self.write(path, data)
        # Actual ELF fixture instead of arbitrary placeholder bytes at
        # executable paths. Profile verification must reject placeholders.
        self.write("static.c", b"void _start(void) {}\n")
        binary = self.root / "static"
        subprocess.run(["cc", "-nostdlib", "-static", "-no-pie", "-Wl,-z,noexecstack",
                        str(self.root / "static.c"), "-o", str(binary)], check=True)
        self.program = binary.read_bytes()
        obj = self.root / "static.o"
        lib = self.root / "static.a"
        subprocess.run(["cc", "-c", str(self.root / "static.c"), "-o", str(obj)], check=True)
        subprocess.run(["ar", "rcs", str(lib), str(obj)], check=True)
        self.write("sysroot/lib/libdunit_ui.a", lib.read_bytes())
        self.write("sysroot/lib/libdunit_posix_sockets.a", lib.read_bytes())
        profile = load_profile("dwm")
        for app in profile["apps"] + profile["c_apps"] + profile.get("libexec", []) + load_profile("full")["libexec"] + ["test_only"]:
            self.write("apps/" + app, self.program)

    def write(self, path, data):
        target = self.root / path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_bytes(data)

    def build_loader(self, *linker_flags):
        self.write("loader.c", b"void loader_entry(void) {}\n")
        libc = self.args.sysroot_dir / "lib/libc.so"
        subprocess.run(["cc", "-shared", "-fPIC", "-nostdlib", "-Wl,-e,loader_entry",
                        "-Wl,-z,noexecstack", str(self.root / "loader.c"),
                        *linker_flags, "-o", str(libc)], check=True)
        self.write("sysroot/lib/ld-musl-x86_64.so.1", libc.read_bytes())

    def dwm_release_entries(self):
        self.args.profile = "dwm"
        self.args.config = "limine_dwm.conf"
        self.write("toolchain/tcc", self.program)
        self.write("toolchain/lua", self.program)
        self.args.tcc_bin = self.root / "toolchain/tcc"
        self.args.lua_bin = self.root / "toolchain/lua"
        self.write("assets/dwm/default.toml", b'[application.gui_server]\nexec = "/app/gui_server"\n')
        return dict(collect(self.args))

    def test_minimal_drops_stale_gui_tests_services_and_toolchain(self):
        self.write("sysroot/lib/libc.so", b"stale libc")
        self.write("sysroot/lib/ld-musl-x86_64.so.1", b"stale interpreter")
        entries = dict(collect(self.args))
        verify_entries(entries, "minimal")
        self.assertEqual(entries, read_archive(pack(sorted(entries.items()))))
        self.assertNotIn("/app/gui_server", entries)
        self.assertNotIn("/system/libexec/gui_welcome", entries)
        self.assertNotIn("/system/boot-services/live-welcome.policy", entries)
        self.assertNotIn("/system/include/header.h", entries)
        self.assertNotIn("/system/lib/libdunit_ui.a", entries)
        self.assertNotIn("/system/lib/libdunit_posix_sockets.a", entries)
        self.assertNotIn(LIBC_SO, entries)
        self.assertNotIn(MUSL_INTERPRETER, entries)
        self.assertNotIn("/assets/fonts/font.ttf", entries)
        self.assertIn("/app/init", entries)
        self.assertIn("/system/libexec/netd", entries)
        self.assertIn("/system/boot-services/netd.toml", entries)
        self.assertIn("/system/share/network/defaults.toml", entries)

    def test_pbc_github_source_profile_is_explicit_and_never_ambient(self):
        from image_profile import ROOT
        from pbc_github_source_profile import source_fetch_files, ROOTS, GLOBAL_BROWSER_ROOTS
        Opt = {"pbc_github_source_fetch_v1": True}
        sealed = source_fetch_files(ROOT)
        self.assertEqual(len(sealed), 3)
        self.assertEqual(len(sealed[ROOTS]), 1451)
        self.write("apps/pbc_fetcher", self.program)
        for profile in ("minimal", "dwm"):
            with self.subTest(profile=profile):
                self.args.profile = profile
                self.args.config = load_profile(profile)["boot_config"]
                self.args.pbc_github_source_fetch_v1 = False
                if profile == "dwm":
                    self.build_loader()
                    stock = self.dwm_release_entries()
                else:
                    stock = dict(collect(self.args))
                verify_entries(stock, profile)
                self.assertFalse(sealed.keys() & stock.keys())
                self.assertNotIn("/system/libexec/pbc_fetcher", stock)
                self.args.pbc_github_source_fetch_v1 = True
                active = dict(collect(self.args))
                verify_entries(active, profile, **Opt)
                verify_entries(read_archive(pack(sorted(active.items()))), profile, **Opt)
                self.assertEqual(set(active)-set(stock), set(sealed) | {"/system/libexec/pbc_fetcher"})
                for path, data in stock.items():
                    if path != "/system/share/dunit-image.json":
                        self.assertEqual(active[path], data)
                meta=json.loads(active["/system/share/dunit-image.json"])
                ordinary=json.loads(stock["/system/share/dunit-image.json"])
                self.assertEqual(meta, {**ordinary, "pbc_github_source_fetch_v1": True,
                                       "libexec": ordinary["libexec"] + ["pbc_fetcher"]})
                with self.assertRaises(ValueError):
                    verify_entries(active, profile)
                with self.assertRaises(ValueError):
                    verify_entries(stock, profile, **Opt)
                for path, data in sealed.items():
                    for bad in (b"", data[:-1] + bytes([data[-1] ^ 1])):
                        invalid=dict(active);invalid[path]=bad
                        with self.assertRaisesRegex(ValueError, "immutable PBC source-fetch"):
                            verify_entries(invalid,profile,**Opt)
                    incomplete=dict(active);del incomplete[path]
                    with self.assertRaises(ValueError):
                        verify_entries(incomplete,profile,**Opt)
                for path in (GLOBAL_BROWSER_ROOTS, "/system/boot-services/pbc-fetcher.toml",
                             "/app/pbc_fetcher", "/system/libexec/browser_netd"):
                    with self.assertRaises(ValueError):
                        verify_entries({**active,path: self.program},profile,**Opt)
                incomplete=dict(active);del incomplete["/system/libexec/pbc_fetcher"]
                with self.assertRaises(ValueError):
                    verify_entries(incomplete,profile,**Opt)

    def test_pbc_github_source_profile_refuses_wrong_mode(self):
        with self.assertRaisesRegex(ValueError, "x86_64 Minimal/DWM"):
            load_profile("full", pbc_github_source_fetch_v1=True)
        with self.assertRaisesRegex(ValueError, "x86_64 Minimal/DWM"):
            load_profile("minimal", "aarch64", pbc_github_source_fetch_v1=True)
        self.args.pbc_github_source_fetch_v1=True
        self.args.config="limine_minimal.conf"
        with self.assertRaisesRegex(RuntimeError, "ordinary release"):
            collect(self.args)
        self.args.config="limine_minimal_live.conf"
        self.args.overlay_dir=self.root/"overlay"
        with self.assertRaisesRegex(RuntimeError,"no overlay"):
            collect(self.args)
        self.args.overlay_dir=None
        self.args.services_dir=None
        with self.assertRaisesRegex(RuntimeError,"ordinary release"):
            collect(self.args)

    def test_pbc_github_source_profile_never_uses_changed_host_trust(self):
        from image_profile import ROOT
        from pbc_github_source_profile import source_fetch_files
        store=("images/pbc-github-source-v1/isrg-root-x1.pem",
               "images/minimal/installed-network-v1/pbc-fetcher.toml",
               "userspace/system_apps/pbc_bzip2_fetch.github.policy")
        for path in store:
            self.write(path,(ROOT/path).read_bytes())
        self.assertEqual(source_fetch_files(self.root),source_fetch_files(ROOT))
        for path in store:
            self.write(path,b"foreign input")
            with self.assertRaises(ValueError):
                source_fetch_files(self.root)
            self.write(path,(ROOT/path).read_bytes())

    def test_pbc_github_source_make_keeps_ordinary_stage_and_exact_features(self):
        from image_profile import ROOT
        base=["make","-n","userspace","IMAGE_PROFILE=minimal"]
        plain=subprocess.check_output(base,cwd=ROOT,text=True)
        active=subprocess.check_output(base+["PBC_GITHUB_SOURCE_FETCH_V1=1"],cwd=ROOT,text=True)
        self.assertIn("for app in dsh dufetch calc fsck_dunit pbc init netd;",plain)
        self.assertIn("rm -f build/userspace/*",plain)
        self.assertIn('if [ "0" = "1" ]',plain)
        self.assertIn("for app in dsh dufetch calc fsck_dunit pbc init netd pbc_fetcher;",active)
        self.assertIn("rm -f build/userspace-pbc-github-source-v1/*",active)
        self.assertIn('if [ "$app" = "pbc" ]',active)
        self.assertIn('case "$app" in pbc)',active)
        for flags in ("release-discovery,github-release-fetch","p384-certs,github-release-fetch",
                      "init) app_flags=\"--features github-release-fetch\"",
                      "--locked $app_flags"):
            self.assertIn(flags,active)
        for extra in (["LIMINE_CONFIG=limine_minimal.conf"],["INSTALLED_PBC_V1=1"],
                      ["INITRD_OVERLAY=unreviewed"]):
            result=subprocess.run(base+["PBC_GITHUB_SOURCE_FETCH_V1=1",*extra],
                                  cwd=ROOT,capture_output=True)
            self.assertNotEqual(result.returncode,0)
        for goal in ("disk-image", "pbc-managed", "installed-native-c"):
            result=subprocess.run(["make","-n",goal,"IMAGE_PROFILE=minimal","PBC_GITHUB_SOURCE_FETCH_V1=1"],
                                  cwd=ROOT,capture_output=True)
            self.assertNotEqual(result.returncode,0)

    def test_pbc_github_source_installer_refuses_direct_or_mixed_modes(self):
        from image_profile import ROOT
        from install_disk import userspace_stage
        self.assertEqual(userspace_stage(ROOT,False),ROOT/"build/userspace")
        self.assertEqual(userspace_stage(ROOT,True),ROOT/"build/userspace-pbc-github-source-v1")
        target=self.root/"never-created.img"
        for flags in ([],["--esp-image-only","--disk-root"],["--esp-image-only","--installed-pbc-v1"],
                      ["--esp-image-only","--initrd-overlay",str(self.root)],
                      ["--esp-image-only","--config","limine_minimal.conf"]):
            result=subprocess.run(["python3",str(ROOT/"tools/install_disk.py"),str(target),"--profile","minimal",
                                   "--pbc-github-source-fetch-v1","--no-build",
                                   "--yes-i-know-this-erases-the-disk",*flags],capture_output=True)
            self.assertNotEqual(result.returncode,0)
            self.assertFalse(target.exists())

    def test_pbc_release_entry_is_required_and_no_private_worker_is_packed(self):
        # Even with a separately staged protected executable, a missing public
        # client must fail, not fall back to the mutation-capable artifact.
        self.write("pbc-private/pbc", self.program)
        for profile in ("minimal", "dwm"):
            self.args.profile = profile
            with self.subTest(profile=profile):
                entries = dict(collect(self.args))
                self.assertIn("/app/pbc", entries)
                self.assertNotIn("/system/bin/pbc", entries)
                self.assertNotIn("/system/libexec/pbc_fetcher", entries)
                self.assertFalse(any("pbc-private" in path for path in entries))
        (self.args.userspace_dir / "pbc").unlink()
        for profile in ("minimal", "dwm"):
            self.args.profile = profile
            with self.subTest(profile=profile), self.assertRaisesRegex(RuntimeError, "missing required"):
                collect(self.args)

    def test_missing_required_app_fails_instead_of_shipping_partial_image(self):
        (self.args.userspace_dir / "dsh").unlink()
        with self.assertRaisesRegex(RuntimeError, "missing required minimal application"):
            collect(self.args)

    def test_dwm_has_only_declared_apps_and_assets(self):
        self.args.profile = "dwm"
        self.args.config = "limine_dwm.conf"
        entries = dict(collect(self.args))
        for path in ("/app/gui_server", "/app/dwm_lua", "/system/share/dwm/default.toml", "/system/include/header.h", "/system/lib/libdunit_ui.a"):
            self.assertIn(path, entries)
        self.assertNotIn("/system/tcc/libdunit_ui.a", entries)
        self.assertIn("/system/lib/libdunit_posix_sockets.a", entries)
        self.assertNotIn("/system/tcc/libdunit_posix_sockets.a", entries)
        self.assertNotIn("/system/libexec/net_socket_posix", entries)
        self.assertIn("/system/libexec/netd", entries)
        self.assertIn("/system/libexec/gui_welcome", entries)
        self.assertIn("/system/boot-services/live-welcome.policy", entries)
        self.assertNotIn("/app/gui_welcome", entries)
        self.assertIn("/system/boot-services/netd.toml", entries)
        self.assertIn("/system/share/network/defaults.toml", entries)
        self.assertNotIn("/app/netd", entries)
        for path in ("/app/test_only", "/assets/images/demo.gif", "/system/services/probe.toml"):
            self.assertNotIn(path, entries)

    def test_welcome_policy_is_only_for_stock_live_dwm_config(self):
        self.args.profile = "dwm"
        policy = "/system/boot-services/live-welcome.policy"
        for config in ("limine_sdk_terminal.conf", "limine_test_gui.conf",
                       "limine_test_terminal.conf"):
            with self.subTest(config=config):
                self.args.config = config
                entries = dict(collect(self.args))
                self.assertNotIn(policy, entries)
                self.assertIn("/system/libexec/gui_welcome", entries)
                self.assertIn("/system/boot-services/netd.toml", entries)
                metadata = json.loads(entries["/system/share/dunit-image.json"])
                self.assertNotIn("live-welcome.policy", metadata["boot_services"])
        for config in ("limine_dwm.conf", None):
            self.args.config = config
            entries = dict(collect(self.args))
            self.assertIn(policy, entries)
            metadata = json.loads(entries["/system/share/dunit-image.json"])
            self.assertIn("live-welcome.policy", metadata["boot_services"])

    def test_keyboard_layout_examples_ship_as_optional_desktop_assets(self):
        source = Path(__file__).resolve().parents[1] / "assets/dwm/keyboard"
        examples = {name: (source / name).read_bytes() for name in ("ru.toml", "us.toml")}
        for name, payload in examples.items():
            self.write("assets/dwm/keyboard/" + name, payload)
        default = (self.args.assets_dir / "dwm/default.toml").read_bytes()
        for profile in ("minimal", "dwm", "full"):
            self.args.profile = profile
            self.args.config = load_profile(profile)["boot_config"]
            entries = read_archive(pack(collect(self.args)))
            for name, payload in examples.items():
                path = "/assets/dwm/keyboard/" + name
                if profile == "minimal":
                    self.assertNotIn(path, entries)
                else:
                    self.assertEqual(entries[path], payload)
                # Fragments must not be activated as system profiles.
                self.assertNotIn("/system/share/dwm/keyboard/" + name, entries)
            if profile != "minimal":
                self.assertEqual(entries["/system/share/dwm/default.toml"], default)

    def test_dwm_verifier_rejects_unavailable_registry_app(self):
        self.build_loader()
        entries = self.dwm_release_entries()
        verify_entries(entries, "dwm")
        entries["/system/share/dwm/default.toml"] = b'[application.absent]\n'
        with self.assertRaisesRegex(ValueError, "configured desktop application missing"):
            verify_entries(entries, "dwm")

    def test_dwm_verifier_rejects_missing_configured_wallpaper_or_styles(self):
        self.build_loader()
        entries = self.dwm_release_entries()
        doc = b'[desktop]\nwallpaper = "/assets/wallpapers/example.jpg"\nsdk_theme = "/assets/dwm/sdk/iris/dark.dss"\n[shell]\nstylesheet = "/assets/dwm/styles/iris.dss"\n'
        entries["/system/share/dwm/default.toml"] = doc
        assets = ["/assets/wallpapers/example.jpg", "/assets/dwm/sdk/iris/dark.dss", "/assets/dwm/styles/iris.dss"]
        for path in assets:
            with self.assertRaisesRegex(ValueError, "configured desktop resource missing"):
                verify_entries(entries, "dwm")
            entries[path] = b"resource"
        verify_entries(entries, "dwm")

    def test_dwm_verifier_requires_matching_usable_musl_runtime(self):
        self.build_loader()
        entries = self.dwm_release_entries()
        for path in (LIBC_SO, MUSL_INTERPRETER):
            with self.subTest(path=path):
                incomplete = entries.copy()
                del incomplete[path]
                with self.assertRaisesRegex(ValueError, "missing dynamic runtime"):
                    verify_entries(incomplete, "dwm")
        verify_entries(read_archive(pack(sorted(entries.items()))), "dwm")
        entries[LIBC_SO] = b"wrong libc"
        with self.assertRaisesRegex(ValueError, "differs"):
            verify_entries(entries, "dwm")
        entries[MUSL_INTERPRETER] = entries[LIBC_SO]
        with self.assertRaisesRegex(ValueError, "invalid dynamic runtime"):
            verify_entries(entries, "dwm")

    def test_dwm_verifier_rejects_musl_with_external_dependency(self):
        self.build_loader()
        dependency = self.args.sysroot_dir / "lib/libc.so"
        self.write("toolchain/libfixture.so", dependency.read_bytes())
        self.build_loader("-Wl,--no-as-needed", str(self.root / "toolchain/libfixture.so"))
        with self.assertRaisesRegex(ValueError, "external DT_NEEDED"):
            verify_entries(self.dwm_release_entries(), "dwm")

    def test_dwm_verifier_rejects_unmapped_dynamic_table(self):
        self.build_loader()
        entries = self.dwm_release_entries()
        image = bytearray(entries[MUSL_INTERPRETER])
        phoff, = struct.unpack_from("<Q", image, 32)
        phsize, phnum = struct.unpack_from("<HH", image, 54)
        offset = next(position for position in range(phoff, phoff + phnum * phsize, phsize)
                      if struct.unpack_from("<I", image, position)[0] == 2)
        struct.pack_into("<Q", image, offset + 16, 0)
        entries[LIBC_SO] = entries[MUSL_INTERPRETER] = bytes(image)
        with self.assertRaisesRegex(ValueError, "unmapped dynamic table"):
            verify_entries(entries, "dwm")

    def test_full_developer_profile_keeps_existing_smoke_fixtures(self):
        self.args.profile = "full"
        self.args.config = "limine_test_terminal.conf"
        entries = dict(collect(self.args))
        self.assertIn("/app/test_only", entries)
        self.assertIn("/system/services/probe.toml", entries)
        self.assertEqual(entries["/system/share/dwm/default.toml"], b"test desktop")

    def test_verifier_rejects_payload_leaks_and_wrong_metadata(self):
        entries = dict(collect(self.args))
        entries["/app/gui_server"] = b"unexpected"
        with self.assertRaises(ValueError):
            verify_entries(entries, "minimal")
        del entries["/app/gui_server"]
        entries["/system/share/dunit-image.json"] = b'{}'
        with self.assertRaises(ValueError):
            verify_entries(entries, "minimal")

    def test_overlay_adds_metadata_and_replaces_app_without_mutating_sources(self):
        overlay = self.root / "overlay"
        self.write("overlay/app/dsh", b"SDK executable")
        self.write("overlay/system/share/dunit/apps/demo/dunit.toml", b"manifest")
        self.args.overlay_dir = overlay
        entries = dict(collect(self.args))
        self.assertEqual(entries["/app/dsh"], b"SDK executable")
        self.assertEqual(entries["/system/share/dunit/apps/demo/dunit.toml"], b"manifest")
        self.assertEqual((self.args.userspace_dir / "dsh").read_bytes(), self.program)
        self.assertEqual(entries, read_archive(pack(sorted(entries.items()))))
        (overlay / "escape").symlink_to(self.args.assets_dir, target_is_directory=True)
        with self.assertRaisesRegex(RuntimeError, "symlinks"):
            collect(self.args)

    def test_packaged_executables_run_and_sources_and_sdk_objects_remain_intact(self):
        self.write("program.c", b'#include <stdio.h>\nint main(void) {puts("packed ELF works"); return 7;}\n')
        source = self.root / "program.c"
        executable = self.args.userspace_dir / "dsh"
        subprocess.run(["cc", "-g", "-no-pie", str(source), "-o", str(executable)], check=True)
        original = executable.read_bytes()
        self.args.profile = "full"
        obj = self.root / "sysroot/lib/crt1.o"
        obj.parent.mkdir(parents=True,exist_ok=True)
        subprocess.run(["cc", "-c", "-g", str(source), "-o", str(obj)], check=True)
        object_bytes = obj.read_bytes()
        self.args.overlay_dir = self.root / "overlay"
        self.write("assets/elf-copy", original)
        self.write("overlay/tests/elf-copy", original)
        for tool in ("lua", "luac", "tcc"):
            self.write("toolchain/" + tool, original)
            setattr(self.args, tool + "_bin", self.root / "toolchain" / tool)
        entries = dict(collect(self.args))
        self.assertLess(len(entries["/app/dsh"]), len(original))
        self.assertEqual(executable.read_bytes(), original)
        self.assertEqual(entries["/system/lib/crt1.o"], object_bytes)
        self.assertEqual(entries["/system/tcc/crt1.o"], object_bytes)
        self.assertEqual(entries["/assets/elf-copy"], original)
        self.assertEqual(entries["/tests/elf-copy"], original)
        for tool in ("lua", "luac", "tcc"):
            self.assertLess(len(entries["/system/bin/" + tool]), len(original))
            self.assertEqual((self.root / "toolchain" / tool).read_bytes(), original)
        packaged = self.root / "packaged"
        packaged.write_bytes(read_archive(pack(sorted(entries.items())))["/app/dsh"])
        packaged.chmod(0o700)
        result = subprocess.run([str(packaged)], capture_output=True)
        self.assertEqual((result.returncode, result.stdout), (7, b"packed ELF works\n"))

    def test_elf_data_assets_and_explicit_overlays_keep_exact_bytes(self):
        payload = bytearray(64)
        payload[:4] = b"\x7fELF"
        payload[4:7] = b"\x02\x02\x01"  # Unsupported big-endian ELF fixture.
        payload[16:18] = b"\x02\x00"
        payload = bytes(payload)
        self.args.profile = "full"
        self.args.overlay_dir = self.root / "overlay"
        self.write("assets/elf-fixture", payload)
        self.write("overlay/tests/elf-fixture", payload)
        self.write("overlay/app/dsh", payload)
        original_app = (self.args.userspace_dir / "dsh").read_bytes()
        entries = read_archive(pack(collect(self.args)))
        for path in ("/assets/elf-fixture", "/tests/elf-fixture", "/app/dsh"):
            self.assertEqual(entries[path], payload)
        self.assertEqual((self.args.userspace_dir / "dsh").read_bytes(), original_app)

    def test_release_verifier_rejects_invalid_and_cross_arch_program(self):
        entries = dict(collect(self.args))
        for bad in (b"not an executable", self.program[:55]):
            entries["/app/dsh"] = bad
            with self.assertRaisesRegex(ValueError, "invalid native x86_64 program"):
                verify_entries(entries, "minimal")
        entries = dict(collect(self.args))
        with self.assertRaisesRegex(ValueError, "image metadata does not match"):
            verify_entries(entries, "minimal", "aarch64")
        arm = load_profile("minimal", "aarch64")
        arm_entries = {f"/app/{name}": entries[f"/app/{name}"] for name in arm["apps"]}
        arm_entries["/assets/exec-path"] = entries["/assets/exec-path"]
        arm_entries["/system/share/dunit-image.json"] = (json.dumps(arm, sort_keys=True) + "\n").encode()
        with self.assertRaisesRegex(ValueError, "invalid native aarch64 program"):
            verify_entries(arm_entries, "minimal", "aarch64")
        wrong = bytearray(entries["/app/dsh"])
        struct.pack_into("<H", wrong, 18, 183)
        entries["/app/dsh"] = bytes(wrong)
        with self.assertRaisesRegex(ValueError, "invalid native x86_64 program"):
            verify_entries(entries, "minimal")

    def test_native_static_library_rejects_truncation_and_wrong_arch(self):
        from check_image_profile import verify_static_library
        data = (self.args.sysroot_dir / "lib/libdunit_ui.a").read_bytes()
        verify_static_library(data, "x86_64")
        with self.assertRaisesRegex(ValueError, "aarch64"):
            verify_static_library(data, "aarch64")
        with self.assertRaises(ValueError):
            verify_static_library(data[:80], "x86_64")

    def test_arm_bootstrap_keeps_only_qualified_ordinary_utilities(self):
        arm = load_profile("minimal", "aarch64")
        self.assertEqual(arm["apps"], ["dsh", "dufetch", "calc", "fsck_dunit", "pbc"])
        self.assertEqual(arm.get("libexec", []), [])
        self.assertEqual(arm.get("boot_services", []), [])
        self.assertEqual(arm["boot_config"], "limine_minimal.conf")
        self.assertIn("init", load_profile("minimal")["apps"])

    def test_dual_packer_rejects_x86_as_arm(self):
        from build_dual_bootstrap_iso import native_arm_archive
        original = pack(collect(self.args))
        with self.assertRaisesRegex(ValueError, "expected aarch64"):
            native_arm_archive(self.args.userspace_dir, original)

    def test_archive_rejects_corruption_and_duplicate_paths(self):
        valid = pack([("/app/a", b"a")])
        for data in (valid[:-1], valid + b"trailing", b"invalid", pack([("/a", b"a"), ("/a", b"b")]), pack([("/a//b", b"x")]),
                     pack([("/a/./b", b"x")]), pack([])):
            with self.assertRaises(ValueError):
                read_archive(data)


if __name__ == "__main__":
    unittest.main()
