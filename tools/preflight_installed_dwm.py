#!/usr/bin/env python3
"""Read-only installed DWM placement and DunitFS budget; never build/boot an image."""

from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import re
import stat
import sys
import tomllib

from check_userspace_elf import check, InvalidElf
from dunit_manifest import parse_manifest
from image_profile import ROOT, load_profile
from install_disk import ESP_END_MIB, MIB, SECTOR_SIZE, SYSTEM_END_MIB, _dunitfs_geometry, system_nodes

PROFILE_SOURCE = "images/dwm/profile.json"
DEFAULT_CONFIG = "assets/dwm/default.toml"
RIGHTS = "abi/rights.abi"
FILE_LIMIT = 64 * MIB
TEXT_LIMIT = 64 * 1024
SYSTEM_DIRS = ("/dev", "/devices", "/persist", "/run", "/system/lib", "/tmp", "/users", "/var")
SYSTEM_TOOLS = frozenset(("init", "dsh", "fsck_dunit", "gui_server", "nmcli", "pbc", "dwm_lua", "play"))
CLI_APPS = frozenset(("calc", "dufetch", "rock"))
DEFERRED_PROGRAMS = {
    "setup": "installer authority is not part of the installed DWM projection",
    "gui_shbuf_peer": "development compositor fixture, not an installed user application",
}


def relative_path(value: str) -> PurePosixPath:
    path = PurePosixPath(value)
    if not value or value == "." or path.is_absolute() or path.as_posix() != value or any(
            part == ".." or any(ord(char) < 32 for char in part) for part in path.parts):
        raise ValueError(f"noncanonical source path: {value!r}")
    return path


def source(root: Path, relative: str, *, capture: bool = False,
           limit: int = FILE_LIMIT, allow_empty: bool = False):
    """Fingerprint bytes from one bounded, regular, nonsymlink source."""
    filename = root / relative_path(relative)
    if filename.resolve() != filename:
        raise ValueError(f"symlink or escaping stock source: {relative}")
    try:
        fd = os.open(filename, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    except OSError as error:
        raise ValueError(f"missing or inaccessible stock source: {relative}") from error
    with os.fdopen(fd, "rb") as stream:
        start = os.fstat(fd)
        minimum = 0 if allow_empty else 1
        if not stat.S_ISREG(start.st_mode) or not minimum <= start.st_size <= limit:
            raise ValueError(f"empty, nonregular or oversized stock source: {relative}")
        remaining = start.st_size
        digest = hashlib.sha256()
        captured = bytearray() if capture else None
        while remaining:
            chunk = stream.read(min(remaining, MIB))
            if not chunk:
                raise ValueError(f"stock source shortened during audit: {relative}")
            digest.update(chunk)
            if captured is not None:
                captured.extend(chunk)
            remaining -= len(chunk)
        if stream.read(1):
            raise ValueError(f"stock source grew during audit: {relative}")
        end = os.fstat(fd)
        if (start.st_size, start.st_mtime_ns, start.st_ctime_ns) != (
                end.st_size, end.st_mtime_ns, end.st_ctime_ns):
            raise ValueError(f"stock source changed during audit: {relative}")
    return {"bytes": start.st_size, "sha256": digest.hexdigest()}, captured


def declared_names(profile, roles):
    all_names = set()
    for key in roles:
        values = profile.get(key, [])
        if not isinstance(values, list):
            raise ValueError(f"invalid stock profile list: {key}")
        for name in values:
            if (not isinstance(name, str) or not re.fullmatch(r"[a-z][a-z0-9_.-]{0,63}", name)
                    or name in all_names):
                raise ValueError(f"invalid or duplicate stock role entry: {name!r}")
            all_names.add(name)
            yield key, name


def asset_sources(root, patterns):
    selected = set()
    for pattern in patterns:
        relative_path(pattern)
        paths = set()
        for path in (root / "assets").glob(pattern):
            if path.is_symlink() or path.is_file():
                paths.add(path.relative_to(root).as_posix())
            elif not path.is_dir():
                raise ValueError(f"nonregular stock asset: {path.relative_to(root)}")
        if not paths:
            raise ValueError(f"stock asset pattern matched no files: {pattern}")
        duplicates = selected & paths
        if duplicates:
            raise ValueError(f"duplicate stock asset selection: {min(duplicates)}")
        selected.update(paths)
    return sorted(selected)


def desktop_alias(name):
    parts = PurePosixPath(name).parts
    # The current desktop initrd copies these DWM files a second time at the
    # canonical spelling. Report both live spellings without counting copies.
    return name in ("dwm/default.toml", "dwm/session.toml") or (
        len(parts) == 3 and parts[:2] in (("dwm", "apps"), ("dwm", "widgets"))
        and name.endswith(".toml"))


def data_references(value):
    if isinstance(value, dict):
        for item in value.values():
            yield from data_references(item)
    elif isinstance(value, list):
        for item in value:
            yield from data_references(item)
    elif isinstance(value, str) and value.startswith(("/app/", "/assets/")):
        yield value


def budget(placements):
    # Use the same namespace validation and geometry as the installer. Byte
    # counts distinguish files not built yet from existing zero-byte data.
    nodes = system_nodes({name: b"" for name in placements}, SYSTEM_DIRS)
    system_mib = SYSTEM_END_MIB - ESP_END_MIB
    known_blocks = 0
    unknown = []
    for name, row in placements.items():
        count = row["bytes"]
        if count is None:
            unknown.append(name)
        else:
            known_blocks += (count + SECTOR_SIZE - 1) // SECTOR_SIZE
    versions = {}
    for version in (2, 3):
        geom = _dunitfs_geometry(system_mib * MIB // SECTOR_SIZE, version)
        minimum = geom["data_start"] + known_blocks
        exceeds = len(nodes) > geom["max_nodes"] or minimum > geom["total_blocks"]
        versions[str(version)] = {
            "node_capacity": geom["max_nodes"],
            "metadata_blocks": geom["data_start"],
            "partition_blocks": geom["total_blocks"],
            "lower_bound_blocks_at_current_geometry": minimum,
            "known_overage_blocks": max(0, minimum - geom["total_blocks"]),
            "node_shortfall": max(0, len(nodes) - geom["max_nodes"]),
            "status": "over-limit" if exceeds else "unknown" if unknown else "fits-projection",
        }
    return {"partition_mib": system_mib, "block_bytes": SECTOR_SIZE, "projected_nodes": len(nodes),
            "known_payload_blocks": known_blocks, "unmeasured_targets": sorted(unknown),
            "versions": versions}


def unique_fields(pairs):
    fields = {}
    for key, value in pairs:
        if key in fields:
            raise ValueError(f"duplicate stock profile field: {key}")
        fields[key] = value
    return fields


def plan(root: Path, profile, binaries: Path | None = None):
    root = root.resolve()
    binaries = binaries.resolve() if binaries is not None else None
    profile_record, profile_raw = source(root, PROFILE_SOURCE, capture=True, limit=TEXT_LIMIT)
    if (profile != json.loads(profile_raw, object_pairs_hook=unique_fields)
            or profile.get("name") != "dwm" or not profile.get("desktop")):
        raise ValueError("requires the exact stock DWM profile")
    config_record, config_raw = source(root, DEFAULT_CONFIG, capture=True, limit=TEXT_LIMIT)
    rights_record, _ = source(root, RIGHTS, limit=TEXT_LIMIT)
    config = tomllib.loads(config_raw.decode("utf-8"))
    ids = set(config["application"])
    for section in ("dock", "launcher", "startup"):
        if not set(config[section]["entries"]).issubset(ids):
            raise ValueError(f"unknown stock {section} application")

    placements = {}
    deferred = []
    legacy_paths = {}
    desktop_assets = set()
    missing_manifests = []

    def add(target, origin, role, live, fingerprint):
        if target in placements:
            raise ValueError(f"duplicate installed destination: {target}")
        placements[target] = {"target": target, "source": origin, "role": role,
                              "live_paths": sorted(live), **fingerprint}
        for path in live:
            if path in legacy_paths:
                raise ValueError(f"duplicate live path mapping: {path}")
            legacy_paths[path] = target

    def defer(origin, role, reason, fingerprint):
        deferred.append({"source": origin, "role": role, "reason": reason, **fingerprint})

    for origin in asset_sources(root, profile["assets"]):
        relative = origin.removeprefix("assets/")
        fingerprint, _ = source(root, origin, allow_empty=True)
        if relative == "exec-path":
            defer(origin, "legacy-exec-path", "leave the separately defined rescue exec path unchanged", fingerprint)
            continue
        target = f"/system/share/{relative}"
        live = [f"/{origin}"] + ([target] if desktop_alias(relative) else [])
        add(target, origin, "asset", live, fingerprint)
        desktop_assets.update(str(parent) for parent in PurePosixPath(f"/{origin}").parents
                              if str(parent).startswith("/assets/"))

    roles = tuple(declared_names(profile, ("apps", "c_apps", "libexec")))
    # The stock Live Welcome is a private executable, not an installed
    # desktop app. Match its exact declaration and keep it deferred below.
    public_ids = {name for role, name in roles if role != "libexec"}
    welcome = config["application"].get("gui_welcome", {})
    if (("libexec", "gui_welcome") in roles and
            welcome.get("exec") == "/system/libexec/gui_welcome"):
        public_ids.add("gui_welcome")
    if not ids.issubset(public_ids):
        raise ValueError("stock desktop references an application absent from the image profile")
    for role, name in roles:
        fingerprint = {"bytes": None, "sha256": None}
        if binaries is not None:
            fingerprint, data = source(binaries, name, capture=True)
            try:
                check(data)
            except InvalidElf as error:
                raise ValueError(f"invalid built static DWM program {name}: {error}") from error
        origin = f"build/userspace/{name}"
        if role == "libexec" or name in DEFERRED_PROGRAMS:
            defer(origin, role, DEFERRED_PROGRAMS.get(name, "boot authority requires a separate plan"), fingerprint)
            continue
        if name in SYSTEM_TOOLS:
            add(f"/system/bin/{name}", origin, "system-tool", [f"/app/{name}"], fingerprint)
            continue
        if name not in ids and name not in CLI_APPS:
            raise ValueError(f"stock program has no explicit installed role: {name}")
        add(f"/apps/{name}/bin/{name}", origin, "application", [f"/app/{name}"], fingerprint)
        metadata = f"userspace/system_apps/{name}/dunit.toml"
        metadata_file = root / metadata
        if not metadata_file.exists() and not metadata_file.is_symlink():
            missing_manifests.append(name)
            continue
        manifest_stamp, raw = source(root, metadata, capture=True, limit=TEXT_LIMIT)
        manifest = parse_manifest(raw.decode("utf-8"), Path(metadata), [name], root / RIGHTS)
        if manifest.id != name:
            raise ValueError(f"stock app manifest ID differs from binary: {name}")
        if manifest.icon is not None and manifest.icon not in legacy_paths:
            raise ValueError(f"missing stock icon for {name}: {manifest.icon}")
        add(f"/system/share/dunit/apps/{name}/dunit.toml", metadata, "existing-app-manifest", [], manifest_stamp)

    for role, name in declared_names(profile, ("services", "boot_services")):
        origin = f"services/{'boot/' if role == 'boot_services' else ''}{name}"
        fingerprint, _ = source(root, origin, limit=TEXT_LIMIT)
        defer(origin, role, "installed service and capability policy is not yet approved", fingerprint)
    network_defaults = "assets/network/defaults.toml"
    fingerprint, _ = source(root, network_defaults, limit=TEXT_LIMIT)
    defer(network_defaults, "boot-data", "keep boot-network setup outside the proposed desktop payload", fingerprint)

    references = []
    for path in sorted(set(data_references(config))):
        if path in legacy_paths:
            target = legacy_paths[path]
        elif path in desktop_assets:
            target = "/system/share/" + path.removeprefix("/assets/")
        else:
            raise ValueError(f"unmapped stock DWM default resource or executable: {path}")
        references.append({"live": path, "proposed": target, "binding": "unresolved-in-installed-runtime"})

    return {
        "scope": "read-only stock DWM source projection; no installation or new authority",
        "deployable": False,
        "stock_inputs": {PROFILE_SOURCE: profile_record, DEFAULT_CONFIG: config_record, RIGHTS: rights_record},
        "placements": [placements[key] for key in sorted(placements)],
        "deferred": sorted(deferred, key=lambda row: row["source"]),
        "default_config_references": references,
        "missing_stock_app_manifests": sorted(missing_manifests),
        "unresolved_policy": [
            "installed init remains terminal-only; no DWM display/input or boot grants are made",
            "the current DWM catalog resolves /app and configuration uses /assets; proposed paths require explicit binding",
            "on-device SDK/toolchain inputs and native shared runtimes are outside this source projection",
            "rescue retains its existing archive and file inventory; no Data paths are planned",
        ],
        "budget": budget(placements),
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--userspace-dir", type=Path, help="fingerprint all built stock program ELFs")
    args = parser.parse_args()
    try:
        report = plan(ROOT, load_profile("dwm"), args.userspace_dir)
    except (OSError, ValueError, KeyError) as error:
        print(f"[installed-dwm-preflight] {error}", file=sys.stderr)
        return 2
    print(json.dumps(report, indent=2, sort_keys=True))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
