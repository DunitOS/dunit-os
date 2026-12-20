#!/usr/bin/env python3
"""Create a BIOS/UEFI bootable Dunit OS disk."""

from __future__ import annotations

import argparse
from image_profile import load_profile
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
ESP_START_MIB = 1
ESP_END_MIB = 145
MIN_DISK_MIB = 160
SYSTEM_END_MIB = 177
MIN_DISK_ROOT_MIB = 192
ESP_SIZE_MIB = ESP_END_MIB - ESP_START_MIB
# DunitFS v2 on-disk format — single source of truth is kernel/src/fs/dunitfs.rs.
# These constants and the metadata geometry below MUST stay byte-identical to
# the kernel's `format()`/`Geometry::derive`, so a disk provisioned here mounts
# and the kernel's `load()` accepts it. See format_dunitfs() for the layout.
DUNITFS_MAGIC = b"DUNITFS2"
DUNITFS_VERSION = 2
DUNITFS_MAX_NODES = 64
DUNITFS_NODE_SIZE = 256
DUNITFS_PATH_SIZE = 120
DUNITFS_MAX_EXTENTS = 6
DUNITFS_NODE_TABLE_BLOCKS = DUNITFS_MAX_NODES * DUNITFS_NODE_SIZE // SECTOR_SIZE  # 32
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


def prepare_target(path: Path, size_mib: int, block_device: bool) -> None:
    if block_device:
        reject_mounted_disk(path)
        if not os.access(path, os.R_OK | os.W_OK):
            raise RuntimeError("block device is not readable and writable; run as root")
        return
    if size_mib < MIN_DISK_MIB:
        raise RuntimeError(f"image must be at least {MIN_DISK_MIB} MiB")
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("wb") as image:
        image.truncate(size_mib * 1024 * 1024)


def validate_payload(root: Path, config: Path) -> None:
    required = [
        root / "limine/limine",
        root / "limine/BOOTX64.EFI",
        root / "limine/limine-bios.sys",
        root / "build/kernel.elf",
        config,
    ]
    missing = [str(path) for path in required if not path.is_file()]
    userspace = root / "build/userspace"
    if not userspace.is_dir() or not any(path.is_file() for path in userspace.iterdir()):
        missing.append(str(userspace))
    if missing:
        raise RuntimeError(f"missing install payload: {', '.join(missing)}")


def build_initrd(root: Path, config: Path, profile: str = "full", overlay: Path | None = None) -> Path:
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
        "--userspace-dir", str(root / "build/userspace"),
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
    ] + (["--overlay-dir", str(overlay)] if overlay is not None else []))
    return out


def partition_disk(path: Path, disk_root: bool = False) -> None:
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
            f"{SYSTEM_END_MIB}MiB" if disk_root else "100%",
        ]
    )
    if disk_root:
        run(["parted", "-s", str(path), "mkpart", "DUNIT-DATA", f"{SYSTEM_END_MIB}MiB", "100%"])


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


def format_esp(path: Path, start: int, sectors: int) -> str:
    if sectors % 2:
        raise RuntimeError("ESP size must be aligned to 1024-byte FAT blocks")
    run(
        [
            "mkfs.fat",
            "-F",
            "32",
            "-n",
            "DUNITBOOT",
            "-I",
            f"--offset={start}",
            str(path),
            str(sectors // 2),
        ]
    )
    return f"{path}@@{start * SECTOR_SIZE}"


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
    with path.open("wb") as image:
        image.truncate(sectors * SECTOR_SIZE)
    run(
        [
            "mkfs.fat",
            "-F",
            "32",
            "-n",
            "DUNITBOOT",
            "-I",
            str(path),
            str(sectors // 2),
        ]
    )
    copy_boot_files(root, str(path), config, profile)
    bios_header = (root / "limine/limine-bios-hdd.h").read_text(encoding="ascii")
    bios_payload = bytes(
        int(value, 16) for value in re.findall(r"0x([0-9a-fA-F]{2})", bios_header)
    )
    if len(bios_payload) <= SECTOR_SIZE or bios_payload[510:512] != b"\x55\xaa":
        raise RuntimeError("invalid Limine BIOS HDD payload")
    path.with_name("installer-bios.bin").write_bytes(bios_payload)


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
                    disk_root: bool = False) -> None:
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

    installed_config = root / "build/installed-limine.conf"
    # Keep the installed ESP's existing archive path. The Live ISO uses a
    # distinct filename for Ventoy compatibility.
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
        for label, mode in (("Installed", "installed"), ("Archive Recovery", "recovery")):
            config_text += f"/Dunit Minimal - {label}\n"
            config_text += entry.replace("cmdline: mode=terminal\n",
                                         f"cmdline: mode=terminal dunit.root={mode}\n") + "\n"
    installed_config.write_text(config_text, encoding="utf-8")
    files = [
        (root / "limine/BOOTX64.EFI", "::/EFI/BOOT/BOOTX64.EFI"),
        (root / "build/kernel.elf", "::/boot/kernel.elf"),
        (root / "build/initrd.img", "::/boot/initrd.img"),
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


def _dunitfs_geometry(total_blocks: int) -> dict:
    """Mirror of kernel Geometry::derive — the single geometry formula."""
    bitmap_bytes = (total_blocks + 7) // 8
    bitmap_blocks = (bitmap_bytes + SECTOR_SIZE - 1) // SECTOR_SIZE
    slot_blocks = bitmap_blocks + DUNITFS_NODE_TABLE_BLOCKS
    slot0_start = DUNITFS_FIRST_SLOT_START
    slot1_start = slot0_start + slot_blocks
    data_start = slot1_start + slot_blocks
    return {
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
    block[:8] = DUNITFS_MAGIC
    struct.pack_into("<I", block, 8, DUNITFS_VERSION)
    struct.pack_into("<I", block, 12, SECTOR_SIZE)
    struct.pack_into("<Q", block, 16, geom["total_blocks"])
    struct.pack_into("<Q", block, 24, generation)
    struct.pack_into("<I", block, 32, active_slot)
    struct.pack_into("<I", block, 36, DUNITFS_MAX_NODES)
    struct.pack_into("<I", block, 40, DUNITFS_NODE_SIZE)
    struct.pack_into("<I", block, 44, geom["bitmap_blocks"])
    struct.pack_into("<I", block, 48, geom["slot_blocks"])
    struct.pack_into("<I", block, 52, DUNITFS_MAX_EXTENTS)
    struct.pack_into("<I", block, 56, DUNITFS_PATH_SIZE)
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
        if (path == "/app/init" or path.split("/")[1:3] in
                (["system", "boot-services"], ["system", "libexec"])):
            raise RuntimeError(f"boot-authority path cannot be seeded on System: {path!r}")
        entries[path] = data[offset + path_size:end]
        offset = end
    if offset != len(data):
        raise RuntimeError("trailing bytes in root archive")
    if not any(path.startswith("/app/") and value for path, value in entries.items()):
        raise RuntimeError("root archive contains no runnable application payload")
    return entries


def system_nodes(entries: dict[str, bytes]) -> dict[str, bytes | None]:
    """Create explicit mount directories and all file parents; root is implicit."""
    directories = {"app", "assets", "system", "dev", "tmp", "persist"}
    files = {}
    for path, payload in entries.items():
        relative = path.removeprefix("/")
        parts = relative.split("/")
        if (path == relative or "\0" in path or len(relative.encode()) > DUNITFS_PATH_SIZE
                or any(part in ("", ".", "..") or len(part.encode()) > 64 for part in parts)):
            raise RuntimeError(f"invalid System path: {path!r}")
        directories.update("/".join(parts[:end]) for end in range(1, len(parts)))
        files[relative] = payload
    if directories & files.keys():
        raise RuntimeError("System path is both file and directory")
    nodes = dict.fromkeys(directories)
    nodes.update(files)
    return nodes


def write_all(disk, data: bytes | bytearray) -> None:
    remaining = memoryview(data)
    while remaining:
        written = disk.write(remaining)
        if written is None or not 0 < written <= len(remaining):
            raise OSError("incomplete disk image write")
        remaining = remaining[written:]


def format_dunitfs(path: Path, start: int, sectors: int,
                   entries: dict[str, bytes] | None = None) -> None:
    """Write DunitFS v2 gen=1 slot 0 as the kernel does, optionally seeded."""
    geom = _dunitfs_geometry(sectors)
    if start < 0 or sectors <= geom["data_start"]:
        raise RuntimeError("DunitFS partition is too small")
    nodes = system_nodes(entries) if entries is not None else {}
    if len(nodes) > DUNITFS_MAX_NODES:
        raise RuntimeError("System payload exceeds DunitFS node limit")
    payload_blocks = sum((len(data) + SECTOR_SIZE - 1) // SECTOR_SIZE
                         for data in nodes.values() if data is not None)
    if geom["data_start"] + payload_blocks > sectors:
        raise RuntimeError("System payload exceeds DunitFS partition capacity")

    # Slot 0: [allocation bitmap | node table]. Mark metadata and payload
    # allocated LSB-first. Slot 1 is left zeroed as in kernel format().
    slot = bytearray(geom["slot_blocks"] * SECTOR_SIZE)
    for block in range(geom["data_start"] + payload_blocks):
        slot[block // 8] |= 1 << (block % 8)
    next_block = geom["data_start"]
    payloads = []
    for index, (node_path, data) in enumerate(sorted(nodes.items())):
        at = geom["bitmap_blocks"] * SECTOR_SIZE + index * DUNITFS_NODE_SIZE
        name = node_path.encode()
        blocks = 0 if data is None else (len(data) + SECTOR_SIZE - 1) // SECTOR_SIZE
        struct.pack_into("<BBHB", slot, at, 1, 2 if data is None else 1,
                         0o755 if data is None or node_path.startswith("app/") else 0o644,
                         int(blocks != 0))
        struct.pack_into("<Q", slot, at + 8, 0 if data is None else len(data))
        if blocks:
            struct.pack_into("<QQ", slot, at + 32, next_block, blocks)
            payloads.append((next_block, blocks, data))
            next_block += blocks
        struct.pack_into("<H", slot, at + 128, len(name))
        slot[at + 132:at + 132 + len(name)] = name
        struct.pack_into("<I", slot, at + 252, zlib.crc32(slot[at:at + 252]))

    slot0_off = geom["slot0_start"] * SECTOR_SIZE
    meta = bytearray(geom["data_start"] * SECTOR_SIZE)
    meta[slot0_off:slot0_off + len(slot)] = slot
    sb = _dunitfs_superblock(geom, 1, 0, zlib.crc32(slot))
    meta[0:SECTOR_SIZE] = sb
    meta[SECTOR_SIZE:2 * SECTOR_SIZE] = sb

    with path.open("r+b", buffering=0) as disk:
        info = os.fstat(disk.fileno())
        if stat.S_ISREG(info.st_mode) and info.st_size < (start + sectors) * SECTOR_SIZE:
            raise RuntimeError("DunitFS partition extends beyond regular image")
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


def build_full_disk(target: Path, root: Path, config: Path, profile: str,
                    archive: Path, disk_root: bool) -> None:
    partition_disk(target, disk_root)
    ranges = partition_ranges(target)
    set_partition_type_guid(target, 2, DUNIT_SYSTEM_TYPE_GUID)
    if disk_root:
        set_partition_type_guid(target, 3, DUNIT_DATA_TYPE_GUID)
    fat_image = format_esp(target, *ranges[1])
    copy_boot_files(root, fat_image, config, profile, disk_root)
    format_dunitfs(target, *ranges[2], archive_entries(archive) if disk_root else None)
    if disk_root:
        format_dunitfs(target, *ranges[3])
    run([str(root / "limine/limine"), "bios-install", str(target)])


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("target", type=Path, help="disk image or whole block device")
    parser.add_argument("--image-size-mib", type=int, default=256)
    parser.add_argument("--config", type=Path, default=None)
    parser.add_argument("--profile", choices=("full", "dwm", "minimal"), default="full")
    parser.add_argument("--initrd-overlay", type=Path)
    parser.add_argument("--no-build", action="store_true")
    parser.add_argument("--esp-image-only", action="store_true")
    parser.add_argument("--disk-root", action="store_true",
                        help="opt-in installed Minimal System + Data, regular image only")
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
    selected_config = args.config or Path(load_profile(args.profile)["boot_config"])
    config = selected_config if selected_config.is_absolute() else root / selected_config
    block_device = is_block_device(target)
    if args.disk_root:
        if (args.profile != "minimal" or args.config is not None
                or args.esp_image_only or args.initrd_overlay is not None):
            raise RuntimeError("--disk-root requires stock Minimal without ESP-only or overlay options")
        if block_device or target.is_symlink() or target.resolve().is_relative_to("/dev"):
            raise RuntimeError("--disk-root only supports a named regular image")
        if target.exists() and not target.is_file():
            raise RuntimeError("--disk-root only supports a named regular image")
        if args.image_size_mib < MIN_DISK_ROOT_MIB:
            raise RuntimeError(f"--disk-root requires at least {MIN_DISK_ROOT_MIB} MiB")
    if str(target).startswith("/dev/") and not block_device:
        raise RuntimeError("target under /dev is not an existing whole block device")
    tools = ["mkfs.fat", "mmd", "mcopy"]
    if not args.esp_image_only:
        tools.extend(["parted", "lsblk"])
    if not args.no_build:
        tools.append("make")
    require_tools(tools)
    if not args.no_build:
        subprocess.run(["make", "all", "userspace", f"IMAGE_PROFILE={args.profile}", f"LIMINE_CONFIG={config}"], cwd=root, check=True)
    validate_payload(root, config)
    archive = build_initrd(root, config, args.profile, args.initrd_overlay)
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
            prepare_target(staged, args.image_size_mib, False)
            build_full_disk(staged, root, config, args.profile, archive, True)
            # Flush final boot-loader writes before publishing the staged file.
            with staged.open("rb") as complete:
                os.fsync(complete.fileno())
            staged.replace(target)
    else:
        prepare_target(target, args.image_size_mib, block_device)
        build_full_disk(target, root, config, args.profile, archive, False)
    print(f"[INSTALL] complete: {target}")
    print("[INSTALL] firmware support: BIOS and x86_64 UEFI")
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except (RuntimeError, subprocess.CalledProcessError, OSError) as error:
        print(f"[INSTALL] failed: {error}", file=sys.stderr)
        raise SystemExit(1)
