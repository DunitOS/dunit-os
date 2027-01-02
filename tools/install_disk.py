#!/usr/bin/env python3
"""Create a BIOS/UEFI bootable Dunit OS disk."""

from __future__ import annotations

import argparse
import json
from esp_fat32 import capture_gpt, require_regular, verify_fat32_image, verify_stage3
from image_profile import load_profile
from installed_system import InstalledSystem, load_compact_dwm, load_installed_system
import os
from pathlib import Path
import re
import shutil
import stat
import struct
import subprocess
import sys
import tempfile
import zlib


SECTOR_SIZE = 512
MIB = 1024 * 1024
ESP_START_MIB = 1
ESP_END_MIB = 145
MIN_DISK_MIB = 160
SYSTEM_END_MIB = 177
EXPANDED_SYSTEM_END_MIB = 305
EXPANDED_IMAGE_MIB = 384
# Default GPT: 128 128-byte backup entries and one backup header.
GPT_BACKUP_SECTORS = 128 * 128 // SECTOR_SIZE + 1
MIN_DISK_ROOT_MIB = 192
ESP_SIZE_MIB = ESP_END_MIB - ESP_START_MIB
# Fresh formatted outputs include the 64 MiB Minimal installer payload as
# well as the 144 MiB partition on whole-disk images. One sector/cluster
# clears the FAT32 minimum on both, independent of mkfs's disk heuristics.
ESP_CLUSTER_SECTORS = 1
# DunitFS format — mirror kernel/src/fs/dunitfs.rs exactly. V3 keeps the
# record layout and grows the node table. The legacy formatter remains v2.
DUNITFS_VERSION = 2
DUNITFS_V3_VERSION = 3
DUNITFS_MAX_NODES = 64
DUNITFS_V3_LIMIT_MIB = 16 * 1024
DUNITFS_FORMATS = {
    DUNITFS_VERSION: (b"DUNITFS2", DUNITFS_MAX_NODES),
    DUNITFS_V3_VERSION: (b"DUNITFS3", 1024),
}
DUNITFS_NODE_SIZE = 256
DUNITFS_PATH_SIZE = 120
DUNITFS_MAX_EXTENTS = 6
DUNITFS_FIRST_SLOT_START = 2
DUNITFS_SB_CRC_OFFSET = 508

# Dunit GPT partition policy — single source of truth is kernel/src/storage/policy.rs.
# Mirror the kernel's System and Data type GUIDs instead of using the generic
# Linux data type. The GUIDs select roles, not trust or payload authenticity.
DUNIT_SYSTEM_TYPE_GUID = b"DUNIT\0SYSTEM\0\0\0\x01"
DUNIT_DATA_TYPE_GUID = b"DUNIT\0DATA\0\0\0\0\0\x02"


def run(command: list[str], *, env: dict[str, str] | None = None) -> None:
    print("[INSTALL]", " ".join(command))
    subprocess.run(command, check=True, env=env)


def require_tools(names: list[str]) -> None:
    missing = [name for name in names if shutil.which(name) is None]
    if missing:
        raise RuntimeError(f"missing tools: {', '.join(missing)}")


def is_block_device(path: Path) -> bool:
    try:
        return stat.S_ISBLK(path.stat().st_mode)
    except FileNotFoundError:
        return False


def reject_mounted_disk(path: Path) -> None:
    device_type = subprocess.run(
        ["lsblk", "-dnro", "TYPE", str(path)],
        check=True,
        capture_output=True,
        text=True,
    ).stdout.strip()
    if device_type not in ("disk", "loop"):
        raise RuntimeError("target must be a whole disk, not a partition")
    result = subprocess.run(
        ["lsblk", "-nrpo", "NAME,MOUNTPOINT", str(path)],
        check=True,
        capture_output=True,
        text=True,
    )
    mounted = [line for line in result.stdout.splitlines() if len(line.split(None, 1)) == 2]
    if mounted:
        raise RuntimeError("target or one of its partitions is mounted")


def prepare_target(path: Path, size_mib: int, block_device: bool, *, exclusive: bool = False) -> None:
    if block_device:
        reject_mounted_disk(path)
        if not os.access(path, os.R_OK | os.W_OK):
            raise RuntimeError("block device is not readable and writable; run as root")
        return
    if size_mib < MIN_DISK_MIB:
        raise RuntimeError(f"image must be at least {MIN_DISK_MIB} MiB")
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("xb" if exclusive else "wb") as image:
        image.truncate(size_mib * 1024 * 1024)


def validate_payload(root: Path, config: Path, *, pbc_github_source_fetch_v1: bool = False) -> None:
    required = [
        root / "limine/limine",
        root / "limine/BOOTX64.EFI",
        root / "limine/limine-bios.sys",
        root / "build/kernel.elf",
        config,
    ]
    missing = [str(path) for path in required if not path.is_file()]
    userspace = userspace_stage(root, pbc_github_source_fetch_v1)
    if not userspace.is_dir() or not any(path.is_file() for path in userspace.iterdir()):
        missing.append(str(userspace))
    if missing:
        raise RuntimeError(f"missing install payload: {', '.join(missing)}")


def userspace_stage(root: Path, pbc_github_source_fetch_v1: bool) -> Path:
    return root / ("build/userspace-pbc-github-source-v1" if pbc_github_source_fetch_v1 else "build/userspace")


def build_initrd(root: Path, config: Path, profile: str = "full", overlay: Path | None = None,
                 *, pbc_github_source_fetch_v1: bool = False) -> Path:
    """Pack userspace ELFs + assets + DWM config into build/initrd.img.

    The kernel embeds no application binaries or desktop assets; they ship in
    this Limine-module archive (tools/pack_initrd.py -> kernel/src/initrd.rs).
    gui/boot_blur.bmp is excluded: it is the one asset still embedded in the
    kernel (the boot-background pre-allocator needs it before the VFS exists),
    so shipping it in the archive too would only waste image space.
    """
    out = root / "build/initrd.img"
    run([
        sys.executable,
        str(root / "tools/pack_initrd.py"),
        "--out", str(out),
        "--profile", profile,
        "--userspace-dir", str(userspace_stage(root, pbc_github_source_fetch_v1)),
        "--assets-dir", str(root / "assets"),
        "--services-dir", str(root / "services"),
        "--config", str(config),
        "--sysroot-dir", str(root / "build/dunit-sysroot"),
        "--tcc-dir", str(root / "toolchains/dunit-tcc"),
        "--tcc-bin", str(root / "build/dunit-tcc"),
        "--lua-bin", str(root / "build/dunit-lua"),
        "--luac-bin", str(root / "build/dunit-luac"),
        "--lua-dir", str(root / "third_party/lua/src"),
        "--lua-config", str(root / "config/lua.h"),
        "--lua-build-rsp", str(root / "build/lua-build.rsp"),
        "--exclude", "gui/boot_blur.bmp",
    ] + (["--overlay-dir", str(overlay)] if overlay is not None else [])
      + (["--pbc-github-source-fetch-v1"] if pbc_github_source_fetch_v1 else []))
    if pbc_github_source_fetch_v1:
        from check_image_profile import read_archive, verify_entries
        verify_entries(read_archive(out.read_bytes()), profile, pbc_github_source_fetch_v1=True)
    return out


def _installed_system_end_mib(expanded_system: bool) -> int:
    return EXPANDED_SYSTEM_END_MIB if expanded_system else SYSTEM_END_MIB


def _require_expanded_image(path: Path) -> None:
    if path.is_symlink() or path.resolve().is_relative_to("/dev") or not path.is_file():
        raise RuntimeError("expanded System requires a regular staged image")
    if path.stat().st_size != EXPANDED_IMAGE_MIB * MIB:
        raise RuntimeError("expanded System requires an exact 384 MiB image")


def partition_disk(path: Path, disk_root: bool = False, *, expanded_system: bool = False) -> None:
    if expanded_system:
        if not disk_root:
            raise RuntimeError("expanded System requires an installed disk root")
        _require_expanded_image(path)
    system_end = _installed_system_end_mib(expanded_system)
    run(["parted", "-s", str(path), "mklabel", "gpt"])
    run(
        [
            "parted",
            "-s",
            str(path),
            "mkpart",
            "DUNIT-ESP",
            "fat32",
            f"{ESP_START_MIB}MiB",
            f"{ESP_END_MIB}MiB",
        ]
    )
    run(["parted", "-s", str(path), "set", "1", "esp", "on"])
    run(
        [
            "parted",
            "-s",
            str(path),
            "mkpart",
            "DUNIT-SYSTEM",
            f"{ESP_END_MIB}MiB",
            f"{system_end}MiB" if disk_root else "100%",
        ]
    )
    if disk_root:
        # Keep legacy percent placement untouched. The bounded preview binds
        # the last usable sector, not Parted's percent-end alignment guess.
        data_end = (f"{EXPANDED_IMAGE_MIB * MIB // SECTOR_SIZE - GPT_BACKUP_SECTORS - 1}s"
                    if expanded_system else "100%")
        run(["parted", "-s", str(path), "mkpart", "DUNIT-DATA", f"{system_end}MiB", data_end])


def partition_ranges(path: Path) -> dict[int, tuple[int, int]]:
    result = subprocess.run(
        ["parted", "-sm", str(path), "unit", "s", "print"],
        check=True,
        capture_output=True,
        text=True,
    )
    ranges: dict[int, tuple[int, int]] = {}
    for line in result.stdout.splitlines():
        fields = line.rstrip(";").split(":")
        if not fields or not fields[0].isdigit() or len(fields) < 4:
            continue
        index = int(fields[0])
        start = int(fields[1].removesuffix("s"))
        end = int(fields[2].removesuffix("s"))
        ranges[index] = (start, end - start + 1)
    if 1 not in ranges or 2 not in ranges:
        raise RuntimeError("failed to read the new GPT partition table")
    return ranges


def set_partition_type_guid(path: Path, part_number: int, type_guid: bytes) -> None:
    """Overwrite partition `part_number`'s GPT type GUID and fix every affected CRC.

    parted assigns a generic type GUID to a bare `mkpart`; the Dunit GPT policy
    (kernel/src/storage/policy.rs) requires the installed root to carry the Dunit System
    type GUID so the kernel auto-mounts it by identity. We rewrite the type GUID in both
    the primary and backup partition-entry arrays and recompute the entry-array CRC and
    both GPT header CRCs, exactly like the in-kernel installer's patch path.
    """
    if len(type_guid) != 16:
        raise RuntimeError("GPT type GUID must be 16 bytes")

    def read_header(disk, lba: int) -> bytearray:
        disk.seek(lba * SECTOR_SIZE)
        header = bytearray(disk.read(SECTOR_SIZE))
        if len(header) != SECTOR_SIZE or header[:8] != b"EFI PART":
            raise RuntimeError(f"missing GPT header at LBA {lba}")
        return header

    def patch_entry_array(disk, entries_lba: int, count: int, size: int) -> int:
        disk.seek(entries_lba * SECTOR_SIZE)
        entries = bytearray(disk.read(count * size))
        if len(entries) != count * size:
            raise RuntimeError(f"incomplete GPT entries at LBA {entries_lba}")
        offset = (part_number - 1) * size
        entries[offset : offset + 16] = type_guid
        disk.seek(entries_lba * SECTOR_SIZE)
        write_all(disk, entries)
        return zlib.crc32(entries) & 0xFFFFFFFF

    def rewrite_header(disk, header: bytearray, lba: int, entries_crc: int) -> None:
        header_size = struct.unpack_from("<I", header, 12)[0]
        struct.pack_into("<I", header, 88, entries_crc)
        struct.pack_into("<I", header, 16, 0)
        header_crc = zlib.crc32(header[:header_size]) & 0xFFFFFFFF
        struct.pack_into("<I", header, 16, header_crc)
        disk.seek(lba * SECTOR_SIZE)
        write_all(disk, header)

    with path.open("r+b", buffering=0) as disk:
        primary = read_header(disk, 1)
        primary_entries_lba = struct.unpack_from("<Q", primary, 72)[0]
        backup_header_lba = struct.unpack_from("<Q", primary, 32)[0]
        entry_count = struct.unpack_from("<I", primary, 80)[0]
        entry_size = struct.unpack_from("<I", primary, 84)[0]
        if part_number < 1 or part_number > entry_count or entry_size < 128:
            raise RuntimeError("invalid GPT geometry for type-GUID patch")

        backup = read_header(disk, backup_header_lba)
        backup_entries_lba = struct.unpack_from("<Q", backup, 72)[0]

        entries_crc = patch_entry_array(disk, primary_entries_lba, entry_count, entry_size)
        patch_entry_array(disk, backup_entries_lba, entry_count, entry_size)
        rewrite_header(disk, primary, 1, entries_crc)
        rewrite_header(disk, backup, backup_header_lba, entries_crc)
        os.fsync(disk.fileno())


def _make_fat32(path: Path, start: int, sectors: int, *, verify_regular_esp: bool) -> None:
    if sectors % 2:
        raise RuntimeError("ESP size must be aligned to 1024-byte FAT blocks")
    cluster_option = []
    if verify_regular_esp:
        size = require_regular(path)
        if start < 0 or sectors < 64 * MIB // SECTOR_SIZE or (start + sectors) * SECTOR_SIZE > size:
            raise RuntimeError("invalid FAT32 geometry for a fresh regular installer image")
        cluster_option = ["-s", str(ESP_CLUSTER_SECTORS)]
    offset = [f"--offset={start}"] if start else []
    run(["mkfs.fat", "-F", "32", *cluster_option, "-n", "DUNITBOOT", "-I", *offset,
         str(path), str(sectors // 2)])
    if verify_regular_esp:
        verify_fat32_image(path, start, sectors, ESP_CLUSTER_SECTORS)


def format_esp(path: Path, start: int, sectors: int, *, verify_regular_esp: bool = False) -> str:
    if verify_regular_esp and (start, sectors) != (ESP_START_MIB * MIB // SECTOR_SIZE,
                                                   ESP_SIZE_MIB * MIB // SECTOR_SIZE):
        raise RuntimeError("unexpected ESP geometry for a fresh regular installer image")
    _make_fat32(path, start, sectors, verify_regular_esp=verify_regular_esp)
    return f"{path}@@{start * SECTOR_SIZE}"


def _verify_packaged_esp(path: Path, start: int, sectors: int, fat_image: str, root: Path) -> None:
    geometry = verify_fat32_image(path, start, sectors, ESP_CLUSTER_SECTORS)
    stage3_sha = verify_stage3(fat_image, root / "limine/limine-bios.sys")
    print(f"[INSTALL] FAT32 ESP verified: {geometry.data_clusters} clusters; "
          f"Limine BIOS Stage 3 sha256={stage3_sha}")


def _publish_fresh_image(staged: Path, target: Path) -> None:
    with staged.open("rb") as complete:
        os.fsync(complete.fileno())
    # The stage and destination share a parent filesystem. Never replace a
    # concurrently created destination, even when it is a regular file.
    os.link(staged, target, follow_symlinks=False)


def _publish_bios_companion(staged: Path, target: Path, expected: bytes) -> None:
    if staged.read_bytes() != expected:
        raise RuntimeError("staged installer BIOS payload read-back differs")
    try:
        _publish_fresh_image(staged, target)
    except FileExistsError:
        # An identical companion can be shared without changing it. Refuse
        # symlinks, directories, devices or a different existing payload.
        try:
            fd = os.open(target, os.O_RDONLY | os.O_CLOEXEC | os.O_NOFOLLOW | os.O_NONBLOCK)
            with os.fdopen(fd, "rb") as existing:
                same = (stat.S_ISREG(os.fstat(existing.fileno()).st_mode)
                        and existing.read(len(expected) + 1) == expected)
        except OSError as exc:
            raise RuntimeError("cannot verify existing installer BIOS companion") from exc
        if not same:
            raise RuntimeError("existing installer BIOS companion differs")


def _build_esp_payload(path: Path, root: Path, config: Path, profile: str, sectors: int,
                       *, verify_regular_esp: bool) -> bytes:
    with path.open("xb" if verify_regular_esp else "wb") as image:
        image.truncate(sectors * SECTOR_SIZE)
    _make_fat32(path, 0, sectors, verify_regular_esp=verify_regular_esp)
    copy_boot_files(root, str(path), config, profile)
    if verify_regular_esp:
        _verify_packaged_esp(path, 0, sectors, str(path), root)
    bios_header = (root / "limine/limine-bios-hdd.h").read_text(encoding="ascii")
    bios_payload = bytes(
        int(value, 16) for value in re.findall(r"0x([0-9a-fA-F]{2})", bios_header)
    )
    if len(bios_payload) <= SECTOR_SIZE or bios_payload[510:512] != b"\x55\xaa":
        raise RuntimeError("invalid Limine BIOS HDD payload")
    path.with_name("installer-bios.bin").write_bytes(bios_payload)
    return bios_payload


def build_esp_image(path: Path, root: Path, config: Path, profile: str = "full") -> None:
    # Keep a valid FAT32 volume while avoiding a mostly empty 128 MiB payload
    # in the Minimal ISO. The in-OS installer derives partition size from it.
    size_mib = load_profile(profile).get("installer_esp_mib", ESP_SIZE_MIB)
    payload_bytes = sum(
        p.stat().st_size for p in (root / "build/initrd.img", root / "build/kernel.elf") if p.is_file()
    )
    needed_mib = ((payload_bytes + (24 * 1024 * 1024)) + (32 * 1024 * 1024 - 1)) // (32 * 1024 * 1024) * 32
    size_mib = max(size_mib, needed_mib)
    sectors = size_mib * 1024 * 1024 // SECTOR_SIZE
    path.parent.mkdir(parents=True, exist_ok=True)
    fresh_regular = (not path.exists() and not path.is_symlink()
                     and not path.resolve().is_relative_to("/dev"))
    if not fresh_regular:
        _build_esp_payload(path, root, config, profile, sectors, verify_regular_esp=False)
        return
    bios = path.with_name("installer-bios.bin")
    if path == bios or bios.is_dir():
        raise RuntimeError("invalid standalone BIOS payload destination")
    # Verify both staged outputs before publishing. The companion must be
    # valid and public before the new ESP appears. If the primary name races,
    # a verified newly published companion may remain; we never unlink or
    # replace either public name as rollback for a two-file operation.
    with tempfile.TemporaryDirectory(prefix=".dunit-esp-", dir=path.parent) as scratch:
        staged = Path(scratch) / "esp.img"
        expected = _build_esp_payload(staged, root, config, profile, sectors, verify_regular_esp=True)
        _publish_bios_companion(staged.with_name(bios.name), bios, expected)
        _publish_fresh_image(staged, path)


def load_installed_module_manifest(root: Path) -> set[str]:
    """Read the installed-profile boot-module allowlist (M5 item 8).

    The Live→installed split is declared as data in manifests/installed-modules.txt
    (one module basename per line, `#` comments ignored), not inferred from a
    filename. An installed image carries only the modules listed here; every other
    `module_path:` line from the Live config (installer/recovery payloads) is
    dropped when building the installed ESP's limine.conf.
    """
    manifest = root / "manifests/installed-modules.txt"
    modules: set[str] = set()
    for line in manifest.read_text(encoding="utf-8").splitlines():
        name = line.split("#", 1)[0].strip()
        if name:
            modules.add(name)
    if not modules:
        raise RuntimeError(f"installed-module manifest is empty: {manifest}")
    return modules


def copy_boot_files(root: Path, fat_image: str, config: Path, profile: str = "full",
                    disk_root: bool = False, *, rescue_archive: Path | None = None,
                    compact_dwm: bool = False) -> None:
    env = os.environ.copy()
    env["MTOOLS_SKIP_CHECK"] = "1"
    for directory in ("EFI", "EFI/BOOT", "boot", "boot/limine"):
        run(["mmd", "-i", fat_image, f"::/{directory}"], env=env)

    # The installed system boots from its own ESP, which carries only the
    # persistent-root modules declared in the installed-profile manifest; the
    # installer/recovery payloads (installer-esp.img, installer-bios.bin) are
    # Live-only and are dropped. A `module_path:` line is kept iff its basename
    # is in the manifest, so the split is declared by data, not by a substring.
    installed_modules = load_installed_module_manifest(root)

    def keep_config_line(line: str) -> bool:
        stripped = line.lstrip()
        if not stripped.startswith("module_path:"):
            return True
        basename = stripped.split(":", 1)[1].strip().rsplit("/", 1)[-1]
        return basename in installed_modules

    installed_config = (rescue_archive.with_name("installed-limine.conf") if rescue_archive
                        else root / "build/installed-limine.conf")
    # Keep the installed ESP's existing archive path. The Live ISO uses a
    # distinct filename for Ventoy compatibility.
    if profile == "minimal" and config.name == "limine_minimal_live.conf":
        config = root / "limine_minimal.conf"
    config_lines = config.read_text(encoding="utf-8").splitlines(keepends=True)
    installed_lines = (
        line.replace("boot():/boot/root-archive.bin", "boot():/boot/initrd.img")
        if line.lstrip().startswith("module_path:") else line
        for line in config_lines
    )
    config_text = "".join(filter(keep_config_line, installed_lines))
    if disk_root:
        header, separator, entry = config_text.partition("/Dunit Minimal - Terminal\n")
        if not separator or entry.count("cmdline: mode=terminal\n") != 1:
            raise RuntimeError("expected the stock Minimal terminal boot entry")
        header, changed = re.subn(r"^timeout: 0$", "timeout: 3", header, flags=re.MULTILINE)
        if changed != 1:
            raise RuntimeError("expected the stock Minimal boot timeout")
        config_text = header
        installed_mode = "session-v1" if rescue_archive is not None else "installed"
        entries = (("Installed", installed_mode), ("Archive Recovery", "recovery"))
        if compact_dwm:
            if rescue_archive is None:
                raise RuntimeError("compact Installed DWM requires the independent rescue")
            entries = (("Installed DWM (compact)", "dwm-v1"), *entries)
        for label, mode in entries:
            config_text += f"/Dunit Minimal - {label}\n"
            config_text += entry.replace("cmdline: mode=terminal\n",
                                         f"cmdline: mode=terminal dunit.root={mode}\n") + "\n"
    installed_config.write_text(config_text, encoding="utf-8")
    files = [
        (root / "limine/BOOTX64.EFI", "::/EFI/BOOT/BOOTX64.EFI"),
        (root / "build/kernel.elf", "::/boot/kernel.elf"),
        (rescue_archive or root / "build/initrd.img", "::/boot/initrd.img"),
        (installed_config, "::/boot/limine/limine.conf"),
        (root / "limine/limine-bios.sys", "::/boot/limine/limine-bios.sys"),
    ]
    optional = [
        (root / "assets/gui/background.png", "::/boot/background.png"),
        (root / "assets/boot/limine.png", "::/boot/limine.png"),
    ]
    if not load_profile(profile)["desktop"]:
        optional = []
    for source, destination in files + [item for item in optional if item[0].is_file()]:
        if not source.is_file():
            raise RuntimeError(f"missing install payload: {source}")
        run(["mcopy", "-o", "-i", fat_image, str(source), destination], env=env)


def _dunitfs_geometry(total_blocks: int, version: int = DUNITFS_VERSION) -> dict:
    """Mirror of kernel Geometry::derive — the single geometry formula."""
    if version not in DUNITFS_FORMATS:
        raise RuntimeError(f"unsupported DunitFS version: {version}")
    if version == DUNITFS_V3_VERSION and total_blocks > DUNITFS_V3_LIMIT_MIB * MIB // SECTOR_SIZE:
        raise RuntimeError(f"DunitFS v3 partition exceeds {DUNITFS_V3_LIMIT_MIB // 1024} GiB")
    magic, max_nodes = DUNITFS_FORMATS[version]
    bitmap_bytes = (total_blocks + 7) // 8
    bitmap_blocks = (bitmap_bytes + SECTOR_SIZE - 1) // SECTOR_SIZE
    node_table_blocks = max_nodes * DUNITFS_NODE_SIZE // SECTOR_SIZE
    slot_blocks = bitmap_blocks + node_table_blocks
    slot0_start = DUNITFS_FIRST_SLOT_START
    slot1_start = slot0_start + slot_blocks
    data_start = slot1_start + slot_blocks
    return {
        "version": version,
        "magic": magic,
        "max_nodes": max_nodes,
        "total_blocks": total_blocks,
        "bitmap_blocks": bitmap_blocks,
        "slot_blocks": slot_blocks,
        "slot0_start": slot0_start,
        "slot1_start": slot1_start,
        "data_start": data_start,
    }
def _dunitfs_superblock(geom: dict, generation: int, active_slot: int,
                        slot_crc: int) -> bytes:
    """Mirror of kernel SuperBlock::encode (little-endian, CRC over [..508])."""
    block = bytearray(SECTOR_SIZE)
    block[:8] = geom["magic"]
    struct.pack_into("<I", block, 8, geom["version"])
    struct.pack_into("<I", block, 12, SECTOR_SIZE)
    struct.pack_into("<Q", block, 16, geom["total_blocks"])
    struct.pack_into("<Q", block, 24, generation)
    struct.pack_into("<I", block, 32, active_slot)
    struct.pack_into("<I", block, 36, geom["max_nodes"])
    struct.pack_into("<I", block, 40, DUNITFS_NODE_SIZE)
    struct.pack_into("<I", block, 44, geom["bitmap_blocks"])
    struct.pack_into("<I", block, 48, geom["slot_blocks"])
    struct.pack_into("<I", block, 52, DUNITFS_MAX_EXTENTS)
    struct.pack_into("<I", block, 56, DUNITFS_PATH_SIZE)
    # Bytes 60..64 are reserved in v2; v3 requires a zero feature word.
    struct.pack_into("<Q", block, 64, geom["slot0_start"])
    struct.pack_into("<Q", block, 72, geom["slot1_start"])
    struct.pack_into("<Q", block, 80, geom["data_start"])
    struct.pack_into("<I", block, 88, slot_crc)
    struct.pack_into("<I", block, DUNITFS_SB_CRC_OFFSET,
                     zlib.crc32(bytes(block[:DUNITFS_SB_CRC_OFFSET])) & 0xFFFFFFFF)
    return bytes(block)
def archive_entries(file: Path) -> dict[str, bytes]:
    """Read the exact Minimal files that also ship independently on the ESP."""
    from pack_initrd import MAGIC

    data = file.read_bytes()
    if len(data) < 12 or data[:8] != MAGIC:
        raise RuntimeError("invalid root archive header")
    count, = struct.unpack_from("<I", data, 8)
    if not 0 < count <= DUNITFS_MAX_NODES:
        raise RuntimeError("invalid root archive entry count")
    entries: dict[str, bytes] = {}
    offset = 12
    for _ in range(count):
        if len(data) - offset < 8:
            raise RuntimeError("truncated root archive entry header")
        path_size, size = struct.unpack_from("<II", data, offset)
        offset += 8
        end = offset + path_size + size
        if not 1 < path_size <= DUNITFS_PATH_SIZE + 1 or end > len(data):
            raise RuntimeError("invalid root archive entry length")
        try:
            path = data[offset:offset + path_size].decode("utf-8")
        except UnicodeDecodeError as error:
            raise RuntimeError("invalid root archive path encoding") from error
        if not path.startswith(("/app/", "/assets/", "/system/")) or path in entries:
            raise RuntimeError(f"unexpected or duplicate root archive path: {path!r}")
        entries[path] = data[offset + path_size:end]
        offset = end
    if offset != len(data):
        raise RuntimeError("trailing bytes in root archive")
    authority = {path for path in entries if path == "/app/init" or path.split("/")[1:3] in
                 (["system", "boot-services"], ["system", "libexec"])}
    if authority:
        # The scoped Minimal Live catalog is deliberately not copied to the
        # legacy installed System. Other authority-bearing archives remain
        # rejected; even recognized boot files are never seeded.
        minimal = load_profile("minimal")
        allowed = {"/app/init"} | {f"/system/libexec/{name}" for name in minimal["libexec"]} | {
            f"/system/boot-services/{name}" for name in minimal["boot_services"]}
        metadata = (json.dumps(minimal, sort_keys=True) + "\n").encode()
        if authority != allowed or entries.get("/system/share/dunit-image.json") != metadata:
            raise RuntimeError("boot-authority path cannot be seeded on System")
        for path in authority:
            del entries[path]
    if not any(path.startswith("/app/") and value for path, value in entries.items()):
        raise RuntimeError("root archive contains no runnable application payload")
    return entries


def system_nodes(entries: dict[str, bytes],
                 directories: tuple[str, ...] | None = None) -> dict[str, bytes | None]:
    """Create explicit mount directories and all file parents; root is implicit."""
    dirs: set[str] = set()

    def tree_path(path: str) -> str:
        relative = path.removeprefix("/")
        parts = relative.split("/")
        if (path == relative or "\0" in path or len(relative.encode()) > DUNITFS_PATH_SIZE
                or any(part in ("", ".", "..") or len(part.encode()) > 64 for part in parts)):
            raise RuntimeError(f"invalid System path: {path!r}")
        dirs.update("/".join(parts[:end]) for end in range(1, len(parts)))
        return relative

    if directories is None:
        directories = ("/app", "/assets", "/system", "/dev", "/tmp", "/persist")
    for path in directories:
        dirs.add(tree_path(path))
    files = {tree_path(path): payload for path, payload in entries.items()}
    if dirs & files.keys():
        raise RuntimeError("System path is both file and directory")
    nodes = dict.fromkeys(dirs)
    nodes.update(files)
    return nodes


def _dunitfs_payload_blocks(geom: dict, nodes: dict[str, bytes | None]) -> int:
    if geom["total_blocks"] <= geom["data_start"]:
        raise RuntimeError("DunitFS partition is too small")
    if len(nodes) > geom["max_nodes"]:
        raise RuntimeError("System payload exceeds DunitFS node limit")
    payload_blocks = sum((len(data) + SECTOR_SIZE - 1) // SECTOR_SIZE
                         for data in nodes.values() if data is not None)
    if geom["data_start"] + payload_blocks > geom["total_blocks"]:
        raise RuntimeError("System payload exceeds DunitFS partition capacity")
    return payload_blocks


def write_all(disk, data: bytes | bytearray) -> None:
    remaining = memoryview(data)
    while remaining:
        written = disk.write(remaining)
        if written is None or not 0 < written <= len(remaining):
            raise OSError("incomplete disk image write")
        remaining = remaining[written:]


def format_dunitfs(path: Path, start: int, sectors: int,
                   entries: dict[str, bytes] | None = None, *,
                   version: int = DUNITFS_VERSION,
                   directories: tuple[str, ...] | None = None,
                   executables: frozenset[str] = frozenset()) -> None:
    """Write generation 1 in slot 0 as the kernel does, optionally seeded."""
    geom = _dunitfs_geometry(sectors, version)
    if start < 0:
        raise RuntimeError("DunitFS partition is too small")
    nodes = (system_nodes(entries or {}, directories)
             if entries is not None or directories is not None else {})
    payload_blocks = _dunitfs_payload_blocks(geom, nodes)

    if version == DUNITFS_V3_VERSION and (path.is_symlink() or not path.is_file()):
        raise RuntimeError("DunitFS v3 formatting requires a regular image")
    with path.open("r+b", buffering=0) as disk:
        info = os.fstat(disk.fileno())
        regular = stat.S_ISREG(info.st_mode)
        if version == DUNITFS_V3_VERSION and not regular:
            raise RuntimeError("DunitFS v3 formatting requires a regular image")
        if regular and info.st_size < (start + sectors) * SECTOR_SIZE:
            raise RuntimeError("DunitFS partition extends beyond regular image")

        # Prepare both headers and slots before the first write. Slot 0
        # contains [allocation bitmap | node table]; slot 1 is zero as in
        # kernel format(). The allocation bitmap is LSB first.
        slot0_off = geom["slot0_start"] * SECTOR_SIZE
        slot1_off = geom["slot1_start"] * SECTOR_SIZE
        meta = bytearray(geom["data_start"] * SECTOR_SIZE)
        slot = memoryview(meta)[slot0_off:slot1_off]
        used_bytes, used_bits = divmod(geom["data_start"] + payload_blocks, 8)
        slot[:used_bytes] = b"\xff" * used_bytes
        if used_bits:
            slot[used_bytes] = (1 << used_bits) - 1

        next_block = geom["data_start"]
        payloads = []
        for index, (node_path, data) in enumerate(sorted(nodes.items())):
            at = geom["bitmap_blocks"] * SECTOR_SIZE + index * DUNITFS_NODE_SIZE
            name = node_path.encode()
            blocks = 0 if data is None else (len(data) + SECTOR_SIZE - 1) // SECTOR_SIZE
            executable = node_path.startswith("app/") or "/" + node_path in executables
            struct.pack_into("<BBHB", slot, at, 1, 2 if data is None else 1,
                             0o755 if data is None or executable else 0o644, int(blocks != 0))
            struct.pack_into("<Q", slot, at + 8, 0 if data is None else len(data))
            if blocks:
                struct.pack_into("<QQ", slot, at + 32, next_block, blocks)
                payloads.append((next_block, blocks, data))
                next_block += blocks
            struct.pack_into("<H", slot, at + 128, len(name))
            slot[at + 132:at + 132 + len(name)] = name
            struct.pack_into("<I", slot, at + 252, zlib.crc32(slot[at:at + 252]))

        sb = _dunitfs_superblock(geom, 1, 0, zlib.crc32(slot))
        meta[0:SECTOR_SIZE] = sb
        meta[SECTOR_SIZE:2 * SECTOR_SIZE] = sb
        for block, blocks, data in payloads:
            disk.seek((start + block) * SECTOR_SIZE)
            write_all(disk, data)
            padding = blocks * SECTOR_SIZE - len(data)
            if padding:
                write_all(disk, bytes(padding))
        if payloads:
            os.fsync(disk.fileno())
        disk.seek(start * SECTOR_SIZE)
        write_all(disk, meta)
        os.fsync(disk.fileno())


def validate_installed_ranges(target: Path, ranges: dict[int, tuple[int, int]],
                              data_fs_version: int, *, expanded_system: bool = False) -> None:
    """Verify parted produced the expected installed layout before formatting."""
    if expanded_system:
        _require_expanded_image(target)
        if data_fs_version != DUNITFS_VERSION:
            raise RuntimeError("expanded System requires Data v2")
    sectors_per_mib = MIB // SECTOR_SIZE
    system_end = _installed_system_end_mib(expanded_system)
    esp = (ESP_START_MIB * sectors_per_mib, ESP_SIZE_MIB * sectors_per_mib)
    system = (ESP_END_MIB * sectors_per_mib, (system_end - ESP_END_MIB) * sectors_per_mib)
    if set(ranges) != {1, 2, 3} or ranges[1] != esp or ranges[2] != system:
        raise RuntimeError(f"unexpected GPT layout for DunitFS v{data_fs_version} Data")
    start, sectors = ranges[3]
    tail = target.stat().st_size // SECTOR_SIZE - GPT_BACKUP_SECTORS
    if (start != system_end * sectors_per_mib or start + sectors > tail
            or (expanded_system and start + sectors != tail)):
        raise RuntimeError(f"unexpected GPT bounds for DunitFS v{data_fs_version} Data")
    _dunitfs_payload_blocks(_dunitfs_geometry(sectors, data_fs_version), {})


def build_full_disk(target: Path, root: Path, config: Path, profile: str,
                    archive: Path, disk_root: bool, *, data_fs_version: int = DUNITFS_VERSION,
                    session: InstalledSystem | None = None,
                    system_fs_version: int = DUNITFS_VERSION,
                    compact_dwm: bool = False, expanded_system: bool = False,
                    verify_regular_esp: bool = False) -> None:
    if expanded_system and (
            system_fs_version != DUNITFS_V3_VERSION or data_fs_version != DUNITFS_VERSION
            or session is None or not disk_root or profile != "minimal" or compact_dwm):
        raise RuntimeError("expanded System requires ordinary installed Minimal with System v3 and Data v2")
    if compact_dwm and (system_fs_version != DUNITFS_VERSION or data_fs_version != DUNITFS_VERSION
                        or session is None or not disk_root or profile != "minimal"):
        raise RuntimeError("compact Installed DWM requires the installed Minimal v2/v2 layout")
    if system_fs_version != DUNITFS_VERSION and (
            system_fs_version != DUNITFS_V3_VERSION or session is None or not disk_root
            or profile != "minimal" or target.is_symlink() or not target.is_file()
            or target.resolve().is_relative_to("/dev")):
        raise RuntimeError("DunitFS v3 System requires a regular installed Minimal session image")
    partition_disk(target, disk_root, expanded_system=expanded_system)
    ranges = partition_ranges(target)
    if session is not None or data_fs_version == DUNITFS_V3_VERSION:
        validate_installed_ranges(target, ranges, data_fs_version, expanded_system=expanded_system)
    set_partition_type_guid(target, 2, DUNIT_SYSTEM_TYPE_GUID)
    if disk_root:
        set_partition_type_guid(target, 3, DUNIT_DATA_TYPE_GUID)
    gpt = capture_gpt(target, ranges) if verify_regular_esp else None
    fat_image = format_esp(target, *ranges[1], verify_regular_esp=verify_regular_esp)
    if session is not None:
        copy_boot_files(root, fat_image, config, profile, disk_root, rescue_archive=archive,
                        compact_dwm=compact_dwm)
        format_dunitfs(target, *ranges[2], session.system_files, version=system_fs_version,
                       directories=session.system_directories, executables=session.executables)
        format_dunitfs(target, *ranges[3], version=data_fs_version,
                       directories=session.data_directories)
    else:
        copy_boot_files(root, fat_image, config, profile, disk_root)
        format_dunitfs(target, *ranges[2], archive_entries(archive) if disk_root else None)
        if disk_root:
            format_dunitfs(target, *ranges[3], version=data_fs_version)
    if gpt is not None and capture_gpt(target, ranges).protected != gpt.protected:
        raise RuntimeError("installed formatter modified protected GPT sectors")
    run([str(root / "limine/limine"), "bios-install", str(target)])
    if gpt is not None:
        if capture_gpt(target, ranges).identity != gpt.identity:
            raise RuntimeError("installed BIOS setup changed GPT partition identity")
        _verify_packaged_esp(target, *ranges[1], fat_image, root)


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("target", type=Path, help="disk image or whole block device")
    parser.add_argument("--image-size-mib", type=int, default=256)
    parser.add_argument("--config", type=Path, default=None)
    parser.add_argument("--profile", choices=("full", "dwm", "minimal"), default="full")
    parser.add_argument("--pbc-github-source-fetch-v1", action="store_true",
                        help="explicit stock release ESP-only payload with exact reviewed PBC source route")
    parser.add_argument("--initrd-overlay", type=Path)
    parser.add_argument("--no-build", action="store_true")
    parser.add_argument("--esp-image-only", action="store_true")
    parser.add_argument("--disk-root", action="store_true",
                        help="opt-in installed Minimal System + Data, regular image only")
    parser.add_argument("--installed-system-v1", action="store_true",
                        help="opt in to a disk-backed Minimal session on a new --disk-root image")
    parser.add_argument("--installed-dwm-v1", action="store_true",
                        help="include compact local DWM and add its boot choice to a new installed Minimal image")
    parser.add_argument("--expanded-system-v1", action="store_true",
                        help="opt in to a 160 MiB read-only System v3 on a fresh 384 MiB "
                             "ordinary installed Minimal image (Data v2)")
    parser.add_argument("--installed-native-c-v1", action="store_true",
                        help="add pinned dynamic C fixtures to a new installed Minimal System image")
    parser.add_argument("--installed-pbc-v1", action="store_true",
                        help="add protected PBC to a fresh installed Minimal terminal image with Data v3")
    parser.add_argument("--system-fs-version", type=int, choices=(DUNITFS_V3_VERSION,),
                        default=DUNITFS_VERSION,
                        help="opt in to DunitFS v3 on read-only installed System; default is v2")
    parser.add_argument("--data-fs-version", type=int, choices=(DUNITFS_V3_VERSION,),
                        default=DUNITFS_VERSION,
                        help="opt in to DunitFS v3 on Data with --disk-root; default is v2")
    parser.add_argument(
        "--yes-i-know-this-erases-the-disk",
        action="store_true",
        help="required destructive-operation confirmation",
    )
    return parser.parse_args()


def main() -> int:
    args = parse_args()
    if not args.yes_i_know_this_erases_the_disk:
        print("Refusing to erase target without --yes-i-know-this-erases-the-disk", file=sys.stderr)
        return 2

    root = Path(__file__).resolve().parents[1]
    target = args.target.expanduser().absolute()
    if args.expanded_system_v1 and not (
            args.profile == "minimal" and args.disk_root and args.installed_system_v1
            and args.image_size_mib == EXPANDED_IMAGE_MIB
            and args.system_fs_version == DUNITFS_V3_VERSION and args.data_fs_version == DUNITFS_VERSION
            and not args.installed_dwm_v1 and not args.installed_native_c_v1
            and args.config is None and not args.esp_image_only and args.initrd_overlay is None):
        raise RuntimeError("--expanded-system-v1 requires --profile minimal --disk-root "
                           "--installed-system-v1 --image-size-mib 384 --system-fs-version 3 "
                           "with default Data v2 and no Compact, native-C, or custom payload")
    if args.installed_pbc_v1 and not (
            args.profile == "minimal" and args.disk_root and args.installed_system_v1
            and args.data_fs_version == DUNITFS_V3_VERSION
            and args.system_fs_version == DUNITFS_VERSION
            and not args.expanded_system_v1 and not args.installed_dwm_v1
            and not args.installed_native_c_v1 and args.config is None
            and not args.esp_image_only and args.initrd_overlay is None):
        raise RuntimeError("--installed-pbc-v1 requires fresh stock installed Minimal, System v2, Data v3, no other add-ons")
    selected_config = args.config or Path(load_profile(args.profile)["boot_config"])
    config = selected_config if selected_config.is_absolute() else root / selected_config
    if args.pbc_github_source_fetch_v1:
        if (args.profile not in ("minimal", "dwm") or not args.esp_image_only
                or args.disk_root or args.installed_system_v1 or args.installed_dwm_v1
                or args.installed_pbc_v1 or args.installed_native_c_v1 or args.expanded_system_v1
                or args.initrd_overlay is not None or target.is_symlink()
                or target.resolve().is_relative_to("/dev")
                or config.resolve() != (root / load_profile(args.profile)["boot_config"]).resolve()):
            raise RuntimeError("PBC GitHub source fetch requires explicit stock release ESP-only regular image, no overlay/installed options")
    if args.installed_native_c_v1 and not (args.disk_root and args.installed_system_v1
                                          and args.profile == "minimal"):
        raise RuntimeError("--installed-native-c-v1 requires --profile minimal --disk-root --installed-system-v1")
    if args.system_fs_version == DUNITFS_V3_VERSION and not (
            args.disk_root and args.installed_system_v1 and args.profile == "minimal"):
        raise RuntimeError("--system-fs-version 3 requires --profile minimal --disk-root --installed-system-v1")
    if args.data_fs_version == DUNITFS_V3_VERSION and not args.disk_root:
        raise RuntimeError("--data-fs-version 3 requires --disk-root")
    if args.installed_dwm_v1 and not (
            args.disk_root and args.installed_system_v1 and args.profile == "minimal"
            and not args.installed_native_c_v1 and args.system_fs_version == DUNITFS_VERSION
            and args.data_fs_version == DUNITFS_VERSION):
        raise RuntimeError("--installed-dwm-v1 requires fresh stock installed Minimal with default "
                           "System v2 and Data v2 and no native-C add-on")
    if args.installed_system_v1 and not args.disk_root:
        raise RuntimeError("--installed-system-v1 requires --disk-root")
    block_device = is_block_device(target)
    fresh_regular = (not block_device and not target.exists() and not target.is_symlink()
                     and not target.resolve().is_relative_to("/dev"))
    if args.disk_root:
        if (args.profile != "minimal" or args.config is not None
                or args.esp_image_only or args.initrd_overlay is not None):
            raise RuntimeError("--disk-root requires stock Minimal without ESP-only or overlay options")
        if block_device or target.is_symlink() or target.resolve().is_relative_to("/dev"):
            raise RuntimeError("--disk-root only supports a named regular image")
        if target.exists() and not target.is_file():
            raise RuntimeError("--disk-root only supports a named regular image")
        if args.installed_system_v1 and target.exists():
            raise RuntimeError("--installed-system-v1 requires a new output path")
        if args.image_size_mib < MIN_DISK_ROOT_MIB:
            raise RuntimeError(f"--disk-root requires at least {MIN_DISK_ROOT_MIB} MiB")
        if (args.data_fs_version == DUNITFS_V3_VERSION and
                args.image_size_mib > SYSTEM_END_MIB + DUNITFS_V3_LIMIT_MIB):
            raise RuntimeError(f"DunitFS v3 partition exceeds {DUNITFS_V3_LIMIT_MIB // 1024} GiB")
    if str(target).startswith("/dev/") and not block_device:
        raise RuntimeError("target under /dev is not an existing whole block device")
    tools = ["mkfs.fat", "mmd", "mcopy"]
    if args.installed_native_c_v1:
        tools.append("readelf")
    if not args.esp_image_only:
        tools.extend(["parted", "lsblk"])
    if not args.no_build:
        tools.append("make")
    require_tools(tools)
    if not args.no_build:
        if args.installed_native_c_v1:
            subprocess.run(["make", "installed-native-c"], cwd=root, check=True)
        build_command = ["make", "all", "userspace", f"IMAGE_PROFILE={args.profile}",
                         f"LIMINE_CONFIG={config}"]
        if args.installed_system_v1:
            build_command.append("INSTALLED_SYSTEM_V1=1")
        if args.installed_pbc_v1:
            build_command.append("INSTALLED_PBC_V1=1")
        if args.installed_dwm_v1:
            build_command.append("INSTALLED_DWM_V1=1")
        if args.pbc_github_source_fetch_v1:
            build_command.append("PBC_GITHUB_SOURCE_FETCH_V1=1")
        subprocess.run(build_command, cwd=root, check=True)
    validate_payload(root, config, pbc_github_source_fetch_v1=args.pbc_github_source_fetch_v1)
    session = None
    if args.installed_system_v1:
        system_end = _installed_system_end_mib(args.expanded_system_v1)
        system_sectors = (system_end - ESP_END_MIB) * MIB // SECTOR_SIZE
        geom = _dunitfs_geometry(system_sectors, args.system_fs_version)
        limit = (system_sectors - geom["data_start"]) * SECTOR_SIZE
        session = (load_compact_dwm(root, limit) if args.installed_dwm_v1 else
                   load_installed_system(root, limit, native_c_v1=args.installed_native_c_v1, pbc_v1=args.installed_pbc_v1))
        _dunitfs_payload_blocks(geom, system_nodes(session.system_files, session.system_directories))
    else:
        archive = build_initrd(root, config, args.profile, args.initrd_overlay,
                               pbc_github_source_fetch_v1=args.pbc_github_source_fetch_v1)
    if args.esp_image_only:
        if block_device:
            raise RuntimeError("ESP payload target must be a regular image file")
        build_esp_image(target, root, config, args.profile)
        print(f"[INSTALL] ESP payload ready: {target}")
        return 0
    if args.disk_root:
        # Stage a newly created regular file in the same target directory.
        # Neither parted nor our formatter is ever pointed at a host device.
        target.parent.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(prefix=".dunit-root-", dir=target.parent) as scratch:
            staged = Path(scratch) / "disk.img"
            if session is not None:
                archive = staged.with_name("rescue-initrd.img")
                with archive.open("xb", buffering=0) as rescue:
                    write_all(rescue, session.rescue_archive)
            prepare_target(staged, args.image_size_mib, False, exclusive=True)
            build_full_disk(staged, root, config, args.profile, archive, True,
                            data_fs_version=args.data_fs_version, session=session,
                            system_fs_version=args.system_fs_version,
                            compact_dwm=args.installed_dwm_v1, expanded_system=args.expanded_system_v1,
                            verify_regular_esp=fresh_regular)
            if session is not None or fresh_regular:
                _publish_fresh_image(staged, target)
            else:
                with staged.open("rb") as complete:
                    os.fsync(complete.fileno())
                staged.replace(target)
    elif fresh_regular:
        target.parent.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(prefix=".dunit-image-", dir=target.parent) as scratch:
            staged = Path(scratch) / "disk.img"
            prepare_target(staged, args.image_size_mib, False, exclusive=True)
            build_full_disk(staged, root, config, args.profile, archive, False, verify_regular_esp=True)
            _publish_fresh_image(staged, target)
    else:
        prepare_target(target, args.image_size_mib, block_device)
        build_full_disk(target, root, config, args.profile, archive, False)
    print(f"[INSTALL] complete: {target}")
    print("[INSTALL] firmware support: BIOS and x86_64 UEFI")
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except MemoryError:
        print("[INSTALL] failed: insufficient memory to build disk image", file=sys.stderr)
        raise SystemExit(1)
    except (RuntimeError, subprocess.CalledProcessError, OSError) as error:
        print(f"[INSTALL] failed: {error}", file=sys.stderr)
        raise SystemExit(1)
