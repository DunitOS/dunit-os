#!/usr/bin/env python3
"""Build a fresh, unsigned full System-slot payload from reviewed build inputs.

This is a host artifact composer, not a package installer or a signing/trust
service. It never writes a disk/device, selects a slot, or confirms a boot.
"""
from __future__ import annotations

import argparse
import gzip
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import stat
import tempfile
import tomllib

from check_image_profile import read_archive, verify_entries
from check_kernel_elf import validate_bytes
from image_profile import load_profile
from installed_system import InstalledSystem, load_installed_system, _read_program
from install_disk import format_dunitfs, system_nodes, _dunitfs_geometry, _dunitfs_payload_blocks

ROOT = Path(__file__).resolve().parents[1]
SYSTEM_BYTES = 256 * 1024 * 1024
SECTOR = 512
ARCHIVE_LIMIT = 256 * 1024 * 1024
DWM_MARKER = "/system/share/dunit-dwm.v1"
DWM_CONFIG = ("/assets/dwm/default.toml", "/system/share/dwm/default.toml")
# These are the exact Live-only/boot authority paths that must not be copied
# to an installed profile; the sealed base supplies the installed policy.
LIVE_ONLY = frozenset({
    "/app/setup", "/app/init", "/system/libexec/gui_welcome",
    "/system/boot-services/live-welcome.policy",
    "/system/boot-services/netd.toml", "/system/libexec/netd",
    "/system/share/network/defaults.toml", "/system/services/gui-server.toml",
})
SYSTEM_PROGRAMS = frozenset({"/system/bin/lua", "/system/bin/luac", "/system/bin/tcc"})
CONTENT_PREFIXES = ("/app/", "/assets/", "/system/share/", "/system/lib/",
                    "/system/include/", "/system/tcc/", "/system/src/")


def _digest(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def read_regular(path: Path, limit: int) -> bytes:
    try:
        fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    except OSError as error:
        raise ValueError(f"expected regular input: {path.name}") from error
    with os.fdopen(fd, "rb") as f:
        info = os.fstat(f.fileno())
        if not stat.S_ISREG(info.st_mode) or not 0 < info.st_size <= limit:
            raise ValueError(f"input extent: {path.name}")
        raw = f.read(info.st_size + 1)
    if len(raw) != info.st_size:
        raise ValueError(f"input extent changed: {path.name}")
    return raw


def _without_welcome(raw: bytes) -> bytes:
    text = raw.decode("utf-8")
    original = tomllib.loads(text)
    app = original.get("application", {})
    if app.get("gui_welcome", {}).get("exec") != "/system/libexec/gui_welcome":
        raise ValueError("unexpected Live Welcome application")
    # Keep every other byte/table unchanged; independently compare parsed data.
    pattern = r"(?m)^\[application\.gui_welcome\][ \t]*\n[^\[]*?(?=^\[|\Z)"
    result, count = re.subn(pattern, "", text)
    if count != 1:
        raise ValueError("ambiguous Live Welcome table")
    del app["gui_welcome"]
    if tomllib.loads(result) != original:
        raise ValueError("removing Welcome changed another desktop policy")
    def check(value):
        if isinstance(value, dict):
            for v in value.values():
                check(v)
        elif isinstance(value, list):
            for v in value:
                check(v)
        elif isinstance(value, str) and value in ("gui_welcome", "/system/libexec/gui_welcome"):
            raise ValueError("remaining desktop reference to Live Welcome")
    check(original)
    return result.encode("utf-8")


def compose_full_dwm(base: InstalledSystem, archive: bytes) -> InstalledSystem:
    if not 0 < len(archive) <= ARCHIVE_LIMIT:
        raise ValueError("invalid DWM archive extent")
    stock = read_archive(archive)
    verify_entries(stock, "dwm")
    if (not LIVE_ONLY.issubset(stock) or not SYSTEM_PROGRAMS.issubset(stock)
            or not set(DWM_CONFIG).issubset(stock)):
        raise ValueError("incomplete stock DWM authority/toolchain inventory")
    if stock[DWM_CONFIG[0]] != stock[DWM_CONFIG[1]]:
        raise ValueError("DWM source config aliases differ")
    # The existing stock metadata describes the source graph, not installed
    # authority. No arbitrary boot/service/private executable comes from it.
    remaining = {p: d for p, d in stock.items() if p not in LIVE_ONLY}
    for path in remaining:
        if path not in SYSTEM_PROGRAMS and not path.startswith(CONTENT_PREFIXES):
            raise ValueError(f"unexpected installed DWM source path: {path}")
    if ({DWM_MARKER, "/system/bin/gui_server"} & (remaining.keys() | base.system_files.keys())
            or remaining.keys() & base.system_files.keys()):
        raise ValueError("stock DWM overlaps sealed installed System")
    if remaining["/app/pbc"] == base.system_files["/system/bin/pbc"]:
        raise ValueError("ordinary discovery client equals protected PBC worker")
    config = _without_welcome(remaining[DWM_CONFIG[0]])
    for p in DWM_CONFIG:
        remaining[p] = config
    for app_id, app in tomllib.loads(config.decode()).get("application", {}).items():
        executable = app.get("exec", f"/app/{app_id}")
        if executable not in remaining:
            raise ValueError(f"installed DWM application unavailable: {executable}")
    files = {**remaining, **base.system_files,
             "/system/bin/gui_server": remaining["/app/gui_server"],
             DWM_MARKER: b"DUNIT-DWM-V1\n"}
    executables = base.executables | SYSTEM_PROGRAMS | frozenset({
        "/system/bin/gui_server", "/system/lib/ld-musl-x86_64.so.1",
        *(p for p in remaining if p.startswith("/app/")),
    })
    dirs = tuple(sorted(set(base.system_directories) | {"/apps"}))
    result = InstalledSystem(dirs, files, executables, base.data_directories, base.rescue_archive)
    _check_budget(result)
    return result


def compose_minimal(root: Path, base: InstalledSystem) -> InstalledSystem:
    ordinary = _read_program(root.resolve(), "build/userspace/pbc", 8 * 1024 * 1024)
    if ordinary == base.system_files["/system/bin/pbc"]:
        raise ValueError("ordinary discovery client equals protected PBC worker")
    if "/app/pbc" in base.system_files:
        raise ValueError("duplicate ordinary package client")
    result = InstalledSystem(base.system_directories,
        {**base.system_files, "/app/pbc": ordinary}, base.executables | {"/app/pbc"},
        base.data_directories, base.rescue_archive)
    _check_budget(result)
    return result


def _check_budget(system: InstalledSystem) -> tuple[int, int]:
    nodes = system_nodes(system.system_files, system.system_directories)
    geom = _dunitfs_geometry(SYSTEM_BYTES // SECTOR, version=3)
    blocks = _dunitfs_payload_blocks(geom, nodes)
    return len(nodes), blocks


def _file_receipt(path: Path) -> dict:
    with path.open("rb") as f:
        digest = hashlib.file_digest(f, "sha256").hexdigest()
    return {"size": path.stat().st_size, "sha256": digest}


def write_payload(root: Path, output: Path, profile: str, source_commit: str,
                  archive_path: Path | None, archive_sha: str | None) -> dict:
    if not re.fullmatch(r"[0-9a-f]{40}", source_commit) or source_commit == "0" * 40:
        raise ValueError("explicit nonzero source commit required")
    if profile not in ("minimal", "dwm"):
        raise ValueError("unsupported installed System profile")
    if (output.exists() or output.is_symlink() or not output.parent.is_dir()
            or output.resolve().is_relative_to("/dev")):
        raise ValueError("fresh output directory under an existing parent required")
    root = root.resolve()
    base = load_installed_system(root, SYSTEM_BYTES, pbc_v1=True, network_v1=True)
    source_archive = None
    if profile == "dwm":
        if archive_path is None or not archive_sha or not re.fullmatch(r"[0-9a-f]{64}", archive_sha):
            raise ValueError("full DWM requires explicit reviewed archive and SHA-256")
        raw = read_regular(archive_path, ARCHIVE_LIMIT)
        if _digest(raw) != archive_sha:
            raise ValueError("DWM reviewed archive SHA-256 mismatch")
        system = compose_full_dwm(base, raw)
        source_archive = {"size": len(raw), "sha256": archive_sha}
    else:
        if archive_path is not None or archive_sha is not None:
            raise ValueError("Minimal does not take a desktop archive")
        system = compose_minimal(root, base)
    node_count, blocks = _check_budget(system)
    kernel = read_regular(root / "build/kernel.elf", 32 * 1024 * 1024)
    validate_bytes(kernel)
    # Fresh regular sparse image; never format a caller-owned disk or path.
    with tempfile.TemporaryDirectory(prefix=".dunit-rolling-payload-", dir=output.parent) as tmp:
        stage = Path(tmp) / "payload"
        stage.mkdir()
        image = stage / "System.raw"
        with image.open("xb") as f:
            f.truncate(SYSTEM_BYTES)
        format_dunitfs(image, 0, SYSTEM_BYTES // SECTOR, system.system_files,
                       version=3, directories=system.system_directories,
                       executables=system.executables)
        compressed = stage / "System.raw.gz"
        with image.open("rb") as source, compressed.open("xb") as sink:
            with gzip.GzipFile(filename="", mode="wb", fileobj=sink, mtime=0, compresslevel=6) as out:
                shutil.copyfileobj(source, out, length=65536)
        pins = {"System.raw": _file_receipt(image), "System.raw.gz": _file_receipt(compressed)}
        with gzip.open(compressed, "rb") as decoded:
            check = hashlib.sha256()
            length = 0
            while part := decoded.read(32768):
                length += len(part)
                if length > SYSTEM_BYTES:
                    raise RuntimeError("compressed System exceeds exact extent")
                check.update(part)
        if length != SYSTEM_BYTES or check.hexdigest() != pins["System.raw"]["sha256"]:
            raise RuntimeError("compressed System readback differs")
        for name, data in (("kernel.elf", kernel), ("recovery.bin", system.rescue_archive)):
            (stage / name).write_bytes(data)
            pins[name] = _file_receipt(stage / name)
        receipt = {"format": "DUNIT-UNSIGNED-SYSTEM-PAYLOAD-V1", "profile": profile,
            "architecture": "x86_64", "source_commit": source_commit, "source_archive": source_archive,
            "filesystem": 3, "system_bytes": SYSTEM_BYTES, "nodes": node_count,
            "payload_sectors": blocks, "artifacts": pins,
            "files": [{"path": p, "size": len(b), "sha256": _digest(b),
                       "executable": p in system.executables} for p, b in sorted(system.system_files.items())],
            "data_directories": list(system.data_directories)}
        (stage / "payload.json").write_text(json.dumps(receipt, sort_keys=True, indent=2) + "\n")
        # Publish only into a newly created directory; unlike rename(), an
        # empty directory created by another process can never be replaced.
        output.mkdir()
        created = []
        try:
            for name in (*pins, "payload.json"):
                os.link(stage / name, output / name, follow_symlinks=False)
                created.append(name)
        except Exception:
            for name in reversed(created):
                (output / name).unlink()
            output.rmdir()
            raise
    return receipt


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--profile", choices=("minimal", "dwm"), required=True)
    parser.add_argument("--source-commit", required=True)
    parser.add_argument("--archive", type=Path)
    parser.add_argument("--archive-sha256")
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    receipt = write_payload(ROOT, args.output, args.profile, args.source_commit,
                            args.archive, args.archive_sha256)
    print(f"Unsigned {receipt['profile']} System: {receipt['nodes']} nodes; "
          f"{receipt['artifacts']['System.raw']['sha256']}")


if __name__ == "__main__":
    main()
