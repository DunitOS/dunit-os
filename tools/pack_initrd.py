#!/usr/bin/env python3
"""Pack userspace ELFs + assets + DWM config into a Limine-module initrd archive.

The kernel no longer embeds application binaries or desktop assets via
`include_bytes!`; instead Limine loads this archive as a boot module and the
kernel populates its VFS from it (kernel/src/initrd.rs -> kernel/src/fs/vfs.rs).

Archive format "DUNITRD1" (all integers little-endian, no padding):

    magic:  8 bytes  b"DUNITRD1"
    count:  u32      number of file entries
    entry * count:
        name_len: u32          length of the VFS path in bytes
        data_len: u32          length of the file payload in bytes
        name:     name_len     UTF-8 VFS path, e.g. "/app/calc"
        data:     data_len     raw file bytes

Entries are sorted by path for a deterministic image. Directories are implied
by the paths and recreated by the kernel; they are not stored.
"""

from __future__ import annotations

import argparse
import json
from image_profile import load_profile, ROOT as IMAGE_ROOT
from pbc_github_source_profile import source_fetch_files
import os
from pathlib import Path
import struct
import subprocess
import tempfile
import sys


MAGIC = b"DUNITRD1"

# Configs that build the kernel with `boot-smoke-tests`; for those the desktop
# default must be test.toml (autostarts gui_clients), otherwise default.toml
# (clean desktop). This rule MUST stay in sync with the Makefile KERNEL_FEATURES
# filter (same two basenames) so the kernel feature and the shipped config agree.
SMOKE_CONFIGS = {"limine_test_terminal.conf", "limine_test_gui.conf"}


def dwm_default_source(assets_dir: Path, config: str | None) -> Path:
    smoke = config is not None and os.path.basename(config) in SMOKE_CONFIGS
    return assets_dir / "dwm" / ("test.toml" if smoke else "default.toml")


def collect(args: argparse.Namespace) -> list[tuple[str, bytes]]:
    entries: dict[str, bytes] = {}
    source_fetch = getattr(args, "pbc_github_source_fetch_v1", False)
    profile = load_profile(getattr(args, "profile", "full"),
                           pbc_github_source_fetch_v1=source_fetch)
    # Welcome owns a modal installer window for the stock Live desktop.
    # An SDK/smoke DWM image may also carry an installer module, but manually
    # launching its compositor must not start this unrelated client.
    config = os.path.basename(args.config) if args.config is not None else profile["boot_config"]
    if source_fetch and (config != profile["boot_config"] or args.services_dir is None
                         or getattr(args, "overlay_dir", None) is not None):
        raise RuntimeError("PBC GitHub source fetch requires an ordinary release config/services, no overlay")
    if profile["name"] == "dwm" and config != profile["boot_config"]:
        profile = {**profile, "boot_services": [
            name for name in profile.get("boot_services", []) if name != "live-welcome.policy"
        ]}

    def add(vfs_path: str, host_path: Path, *, executable: bool = False) -> None:
        payload = host_path.read_bytes()
        # Strip declared programs, keeping host symbols for debugging. Assets,
        # SDK objects and explicit overlays are file data, even with ELF magic.
        if executable and payload[:4] == b"\x7fELF" and len(payload) >= 18 and payload[16:18] == b"\x02\x00":
            with tempfile.TemporaryDirectory(prefix="dunit-strip-") as folder:
                output = Path(folder) / "executable"
                subprocess.run(["strip", "--strip-all", "-o", str(output), str(host_path)], check=True)
                payload = output.read_bytes()
        entries[vfs_path] = payload

    userspace = Path(args.userspace_dir)
    sources = (sorted(userspace.iterdir()) if profile["apps"] is None else
               [userspace / name for name in profile["apps"] + profile.get("c_apps", [])])
    for source in sources:
        if source.name in profile.get("libexec", []):
            continue
        if source.suffix == ".so":
            add(f"/system/lib/{source.name}", source, executable=False)
            continue
        if source.is_file():
            add(f"/app/{source.name}", source, executable=True)
        elif profile["apps"] is not None:
            raise RuntimeError(f"missing required {profile['name']} application: {source}")
    for name in profile.get("libexec", []):
        source = userspace / name
        if not source.is_file():
            raise RuntimeError(f"missing boot service executable: {source}")
        add(f"/system/libexec/{name}", source, executable=True)
    entries["/system/share/dunit-image.json"] = (json.dumps(profile, sort_keys=True) + "\n").encode()
    net_defaults = Path(args.assets_dir) / "network" / "defaults.toml"
    if net_defaults.is_file() and (
        profile["desktop"] or profile.get("boot_services") or profile.get("services") is None
    ):
        add("/system/share/network/defaults.toml", net_defaults)

    assets = Path(args.assets_dir)
    excludes = {e.strip("/") for e in args.exclude}
    selected_assets = {p for pattern in profile["assets"] for p in assets.glob(pattern) if p.is_file()}
    for host_path in sorted(selected_assets):
        rel = host_path.relative_to(assets).as_posix()
        if rel in excludes:
            continue
        add(f"/assets/{rel}", host_path)

    if profile["desktop"]:
        # DWM system config tree read by gui_server at /system/share/dwm. default.toml
        # is selected per-config (clean vs smoke); apps/* and widgets/* are globbed
        # generically so no application name is hardcoded in the packer.
        default_src = dwm_default_source(assets, args.config)
        if not default_src.is_file():
            raise RuntimeError(f"missing DWM default config: {default_src}")
        add("/system/share/dwm/default.toml", default_src)
        add("/system/share/dwm/session.toml", assets / "dwm" / "session.toml")
        for sub in ("apps", "widgets"):
            src_dir = assets / "dwm" / sub
            if src_dir.is_dir():
                for host_path in sorted(src_dir.glob("*.toml")):
                    add(f"/system/share/dwm/{sub}/{host_path.name}", host_path)
                # Smoke palettes are explicit fixtures, just like test.toml and
                # test service manifests. Production apps inherit the live theme.
                if args.config is not None and os.path.basename(args.config) in SMOKE_CONFIGS:
                    for host_path in sorted((src_dir / "test").glob("*.toml")):
                        add(f"/system/share/dwm/{sub}/{host_path.name}", host_path)

    # Release profiles name their services explicitly. Developer smoke images
    # retain the existing production services plus their test-only fixtures.
    if args.services_dir is not None:
        services = Path(args.services_dir)
        manifests = (sorted(services.glob("*.toml")) if profile["services"] is None else
                     [services / name for name in profile["services"]])
        for host_path in manifests:
            add(f"/system/services/{host_path.name}", host_path)
        for name in profile.get("boot_services", []):
            add(f"/system/boot-services/{name}", services / "boot" / name)
        smoke = args.config is not None and os.path.basename(args.config) in SMOKE_CONFIGS
        if smoke and profile["name"] == "full":
            test_dir = services / "test"
            if test_dir.is_dir():
                for host_path in sorted(test_dir.glob("*.toml")):
                    add(f"/system/services/{host_path.name}", host_path)

    if source_fetch:
        # Only the on-request fetcher reads this trust. The browser/global
        # certificate store and the ordinary service catalog remain unchanged.
        sealed = source_fetch_files(IMAGE_ROOT)
        if entries.keys() & sealed.keys():
            raise RuntimeError("PBC source-fetch policy overlaps existing archive data")
        entries.update(sealed)

    if profile["toolchain"]:
        # Dunit sysroot for the on-device C toolchain (tcc). Headers + libc.a + crt
        # go under /system so /app/tcc can compile and link C programs on the device
        # itself. Only packed when --sysroot-dir is given (always, in a normal build).
        if args.sysroot_dir is not None:
            sysroot = Path(args.sysroot_dir)
            sdk = sysroot / "share" / "dunit-sdk" / "cross"
            for name, destination in (("profile.json", "/system/share/dunit-sdk/profile.json"),
                                      ("musl-COPYRIGHT", "/system/share/licenses/musl/COPYRIGHT")):
                if (sdk / name).is_file(): add(destination, sdk / name)
            inc = sysroot / "include"
            if inc.is_dir():
                for host_path in sorted(p for p in inc.rglob("*") if p.is_file()):
                    rel = host_path.relative_to(inc).as_posix()
                    add(f"/system/include/{rel}", host_path)
            lib = sysroot / "lib"
            for name in ("libc.a", "libc.so", "ld-musl-x86_64.so.1", "libdunit_ui.a", "libdunit_posix_sockets.a", "crt1.o", "Scrt1.o", "rcrt1.o", "crti.o", "crtn.o"):
                p = lib / name
                if p.is_file():
                    add(f"/system/lib/{name}", p)
                    # crt also under /system/tcc so tcc finds them via -B/CONFIG_TCCDIR
                    if name in ("crt1.o", "crti.o", "crtn.o"):
                        add(f"/system/tcc/{name}", p)

        # System Lua is a normal executable; its complete source SDK permits a real
        # on-device rebuild through the same TCC, with no shell/command-size tricks.
        if args.lua_bin is not None:
            add("/system/bin/lua", Path(args.lua_bin), executable=True)
        if args.luac_bin is not None:
            add("/system/bin/luac", Path(args.luac_bin), executable=True)
        if args.lua_dir is not None:
            source = Path(args.lua_dir)
            for path in sorted(source.iterdir()):
                if path.suffix in (".c", ".h"):
                    add(f"/system/src/lua/{path.name}", path)
        if args.lua_config is not None:
            add("/system/src/lua/dunit-config.h", Path(args.lua_config))
        if args.lua_build_rsp is not None:
            add("/system/src/lua/build.rsp", Path(args.lua_build_rsp))

        # tcc's own runtime (libtcc1.a) and compiler headers (stddef.h/stdarg.h/…)
        # live under /system/tcc = CONFIG_TCCDIR, found by -B/the baked tccdir.
        if args.tcc_dir is not None:
            tccd = Path(args.tcc_dir)
            libtcc1 = tccd / "libtcc1.a"
            if libtcc1.is_file():
                add("/system/tcc/libtcc1.a", libtcc1)
            tinc = tccd / "include"
            if tinc.is_dir():
                for host_path in sorted(p for p in tinc.rglob("*") if p.is_file()):
                    rel = host_path.relative_to(tinc).as_posix()
                    add(f"/system/tcc/include/{rel}", host_path)

        # The on-device compiler itself: /system/bin/tcc (an OS tool, not a bundled
        # /app application), resolved by userspace PATH policy; recovery console uses the explicit path.
        if args.tcc_bin is not None:
            tcc_bin = Path(args.tcc_bin)
            if tcc_bin.is_file():
                add("/system/bin/tcc", tcc_bin, executable=True)

    overlay = getattr(args, "overlay_dir", None)
    if overlay is not None:
        from prepare_net_browser_private_fixture import ORDINARY_GUI_SERVICE, ROOT, viewer_overlay_case
        ordinary_service = entries.get(ORDINARY_GUI_SERVICE)
        overlay_names = set()
        overlay = Path(overlay)
        if overlay.is_symlink() or not overlay.is_dir():
            raise RuntimeError(f"invalid initrd overlay directory: {overlay}")
        for source in sorted(overlay.rglob("*")):
            if source.is_symlink():
                raise RuntimeError(f"symlinks are not allowed in initrd overlays: {source}")
            if source.is_dir():
                continue
            if not source.is_file():
                raise RuntimeError(f"non-regular initrd overlay entry: {source}")
            name = "/" + source.relative_to(overlay).as_posix()
            add(name, source)
            overlay_names.add(name)
        if viewer_overlay_case({name: entries[name] for name in overlay_names}, profile["name"], args.config):
            if ordinary_service != (ROOT / "services/gui-server.toml").read_bytes():
                raise RuntimeError("private Viewer build must start with the one ordinary GUI service")
            # This exact test overlay has one canonical worker boot entry; only
            # that worker starts the sealed compositor, preventing a second.
            del entries[ORDINARY_GUI_SERVICE]
    return sorted(entries.items())


def pack(entries: list[tuple[str, bytes]]) -> bytes:
    out = bytearray()
    out += MAGIC
    out += struct.pack("<I", len(entries))
    for name, data in entries:
        name_bytes = name.encode("utf-8")
        out += struct.pack("<II", len(name_bytes), len(data))
        out += name_bytes
        out += data
    return bytes(out)


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--profile", choices=("full", "dwm", "minimal"), default="full")
    parser.add_argument("--pbc-github-source-fetch-v1", action="store_true",
                        help="include only the reviewed GitHub bzip2 source acquisition policy")
    parser.add_argument("--overlay-dir", type=Path, help="explicit VFS file additions/replacements")
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--userspace-dir", type=Path, required=True)
    parser.add_argument("--assets-dir", type=Path, required=True)
    parser.add_argument("--services-dir", type=Path, default=None,
                        help="dir of init service manifests packed to /system/services")
    parser.add_argument("--config", type=str, default=None,
                        help="limine config path; selects default vs test DWM toml")
    parser.add_argument("--sysroot-dir", type=Path, default=None,
                        help="Dunit sysroot (include/ + lib/) packed to /system for on-device tcc")
    parser.add_argument("--tcc-dir", type=Path, default=None,
                        help="tcc fork dir (libtcc1.a + include/) packed to /system/tcc")
    parser.add_argument("--lua-bin", type=Path, default=None,
                        help="System Lua executable, built by Dunit cross-TCC")
    parser.add_argument("--luac-bin", type=Path, default=None,
                        help="System Lua bytecode compiler, built by Dunit cross-TCC")
    parser.add_argument("--lua-dir", type=Path, default=None,
                        help="Unmodified Lua C sources/headers for on-device TCC")
    parser.add_argument("--lua-config", type=Path, default=None,
                        help="Dunit Lua installation defaults header")
    parser.add_argument("--lua-build-rsp", type=Path, default=None,
                        help="Generated on-device TCC response file")
    parser.add_argument("--tcc-bin", type=Path, default=None,
                        help="the on-device tcc binary, packed to /system/bin/tcc")
    parser.add_argument("--exclude", action="append", default=[],
                        help="asset path (relative to assets dir) to omit, repeatable")
    return parser.parse_args()


def main() -> int:
    args = parse_args()
    entries = collect(args)
    image = pack(entries)
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_bytes(image)
    print(f"[INITRD] packed {len(entries)} files -> {args.out} ({len(image)} bytes)")
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except (RuntimeError, OSError) as error:
        print(f"[INITRD] pack failed: {error}", file=sys.stderr)
        raise SystemExit(1)
