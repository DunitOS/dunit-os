#!/usr/bin/env python3
"""Read the opt-in installed System and independent ESP rescue payloads."""

from dataclasses import dataclass
import json
import os
from pathlib import Path, PurePosixPath
import stat

from check_userspace_elf import check, InvalidElf
from pack_initrd import pack


MANIFEST = Path("images/minimal/installed-system-v1.json")
LAYOUT_MARKER = b"DUNIT-LAYOUT-V1\n"
RESCUE_LIMIT = 2 * 1024 * 1024
TERMINAL_MANIFEST = "/system/services/terminal.toml"
LAYOUT_PATH = "/system/share/dunit-layout.v1"

# Scope guards, not an artifact selection list. The profile manifest chooses
# the payload; these constraints keep a malformed profile from provisioning
# an unbootable System or unrelated artifacts on the recovery ESP.
_REQUIRED_SYSTEM_DIRS = {"/dev", "/devices", "/persist", "/run", "/system/lib",
                         "/tmp", "/users", "/var"}
_REQUIRED_SYSTEM_EXECUTABLES = {"/system/bin/init", "/system/bin/dsh", "/system/bin/fsck_dunit"}
_REQUIRED_SYSTEM_DATA = {TERMINAL_MANIFEST, LAYOUT_PATH}
_DATA_ANCHORS = {"/users", "/var"}
_RESCUE_PATHS = {"/app/dsh", "/assets/exec-path"}


@dataclass(frozen=True)
class InstalledSystem:
    system_directories: tuple[str, ...]
    system_files: dict[str, bytes]
    executables: frozenset[str]
    data_directories: tuple[str, ...]
    rescue_archive: bytes


def _unique_pairs(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise RuntimeError(f"duplicate installed System manifest key: {key!r}")
        result[key] = value
    return result


def _read_bounded(root: Path, source: str, limit: int) -> bytes:
    relative = PurePosixPath(source)
    if relative.is_absolute() or ".." in relative.parts or relative.as_posix() != source:
        raise RuntimeError(f"invalid installed System artifact path: {source!r}")
    path = root / relative
    if not path.resolve().is_relative_to(root) or path.is_symlink() or not path.is_file():
        raise RuntimeError(f"missing or invalid installed System artifact: {source}")
    with path.open("rb") as stream:
        info = os.fstat(stream.fileno())
        if not stat.S_ISREG(info.st_mode) or not 0 < info.st_size <= limit:
            raise RuntimeError(f"installed System artifact exceeds size bound or is empty: {source}")
        data = stream.read(info.st_size + 1)
    if len(data) != info.st_size:
        raise RuntimeError(f"installed System artifact changed during read: {source}")
    return data


def _read_program(root: Path, source: str, limit: int) -> bytes:
    if PurePosixPath(source).parent != PurePosixPath("build/userspace"):
        raise RuntimeError(f"invalid installed System executable source: {source}")
    data = _read_bounded(root, source, limit)
    try:
        check(data)
    except InvalidElf as error:
        raise RuntimeError(f"invalid static installed System ELF {source}: {error}") from error
    return data


def _path_list(value):
    if (not isinstance(value, list) or not all(isinstance(item, str) for item in value)
            or len(value) != len(set(value))):
        raise RuntimeError("invalid or duplicate installed System directory entry")
    return tuple(value)


def _path_map(value):
    if not isinstance(value, dict) or not all(isinstance(item, str) for item in value.values()):
        raise RuntimeError("invalid installed System file map")
    return value


def load_installed_system(root: Path, system_limit: int) -> InstalledSystem:
    """Load only declared artifacts, bounding reads before image staging."""
    root = root.resolve()
    try:
        spec = json.loads(_read_bounded(root, str(MANIFEST), 32 * 1024),
                          object_pairs_hook=_unique_pairs)
    except ValueError as error:
        raise RuntimeError(f"invalid installed System manifest: {error}") from error
    if (not isinstance(spec, dict) or set(spec) != {
            "version", "system_directories", "system_executables", "system_data",
            "data_directories", "rescue_files",
        } or type(spec["version"]) is not int or spec["version"] != 1):
        raise RuntimeError("unsupported installed System manifest")
    directories = _path_list(spec["system_directories"])
    data_dirs = _path_list(spec["data_directories"])
    programs = _path_map(spec["system_executables"])
    assets = _path_map(spec["system_data"])
    rescue = _path_map(spec["rescue_files"])
    if (not _REQUIRED_SYSTEM_DIRS.issubset(directories) or set(data_dirs) != _DATA_ANCHORS
            or not _REQUIRED_SYSTEM_EXECUTABLES.issubset(programs)
            or not _REQUIRED_SYSTEM_DATA.issubset(assets) or set(programs) & set(assets)
            or set(rescue) != _RESCUE_PATHS):
        raise RuntimeError("invalid installed System or rescue layout")

    system_files = {}
    remaining = system_limit
    for target, source in programs.items():
        if not target.startswith(("/system/bin/", "/apps/")):
            raise RuntimeError(f"invalid installed System executable path: {target}")
        data = _read_program(root, source, remaining)
        system_files[target] = data
        remaining -= len(data)
    for target, source in assets.items():
        if (not target.startswith(("/system/services/", "/system/share/"))
                or PurePosixPath(source).parent != MANIFEST.with_suffix("")):
            raise RuntimeError(f"invalid installed System data artifact: {target}")
        limit = min(1024, remaining) if target == TERMINAL_MANIFEST else remaining
        data = _read_bounded(root, source, limit)
        system_files[target] = data
        remaining -= len(data)
    if system_files[LAYOUT_PATH] != LAYOUT_MARKER:
        raise RuntimeError("invalid installed System layout marker")

    # Rescue has no authority-bearing executable or disk system metadata.
    if rescue["/app/dsh"] != programs["/system/bin/dsh"] or rescue["/assets/exec-path"] != "assets/exec-path":
        raise RuntimeError("invalid installed System rescue artifact")
    rescue_dsh = system_files["/system/bin/dsh"]
    rescue_asset = _read_bounded(root, rescue["/assets/exec-path"], 1024)
    if len(rescue_dsh) > RESCUE_LIMIT:
        raise RuntimeError("installed System rescue shell exceeds 2 MiB")
    rescue_archive = pack([("/app/dsh", rescue_dsh), ("/assets/exec-path", rescue_asset)])
    if len(rescue_archive) > RESCUE_LIMIT:
        raise RuntimeError("installed System rescue archive exceeds 2 MiB")
    return InstalledSystem(directories, system_files, frozenset(programs), data_dirs, rescue_archive)
