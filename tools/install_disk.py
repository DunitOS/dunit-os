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
import zlib


SECTOR_SIZE = 512
ESP_START_MIB = 1
ESP_END_MIB = 145
MIN_DISK_MIB = 160
ESP_SIZE_MIB = ESP_END_MIB - ESP_START_MIB
# DunitFS v2 on-disk format — single source of truth is kernel/src/fs/dunitfs.rs.
# These constants and the empty-image geometry below MUST stay byte-identical to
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
# These on-disk bytes MUST stay identical to policy::DUNIT_SYSTEM_TYPE_GUID so the kernel's
# dunitfs::auto_mount recognises the installed root by its Dunit System type GUID. The bytes
# spell "DUNIT\0SYSTEM\0\0\0\x01"; they replace the generic Linux-data GUID that parted would
# otherwise assign (which the kernel policy no longer treats as a DunitFS root).
DUNIT_SYSTEM_TYPE_GUID = bytes(
    [0x44, 0x55, 0x4E, 0x49, 0x54, 0x00, 0x53, 0x59, 0x53, 0x54, 0x45, 0x4D, 0x00, 0x00, 0x00, 0x01]
)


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


def partition_disk(path: Path) -> None:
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
            "100%",
        ]
    )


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
        if header[:8] != b"EFI PART":
            raise RuntimeError(f"missing GPT header at LBA {lba}")
        return header

    def patch_entry_array(disk, entries_lba: int, count: int, size: int) -> int:
        disk.seek(entries_lba * SECTOR_SIZE)
        entries = bytearray(disk.read(count * size))
        offset = (part_number - 1) * size
        entries[offset : offset + 16] = type_guid
        disk.seek(entries_lba * SECTOR_SIZE)
        disk.write(entries)
        return zlib.crc32(entries) & 0xFFFFFFFF

    def rewrite_header(disk, header: bytearray, lba: int, entries_crc: int) -> None:
        header_size = struct.unpack_from("<I", header, 12)[0]
        struct.pack_into("<I", header, 88, entries_crc)
        struct.pack_into("<I", header, 16, 0)
        header_crc = zlib.crc32(header[:header_size]) & 0xFFFFFFFF
        struct.pack_into("<I", header, 16, header_crc)
        disk.seek(lba * SECTOR_SIZE)
        disk.write(header)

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


def copy_boot_files(root: Path, fat_image: str, config: Path, profile: str = "full") -> None:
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
    installed_config.write_text(
        "".join(filter(keep_config_line, installed_lines)),
        encoding="utf-8",
    )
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
def format_dunitfs(path: Path, start: int, sectors: int) -> None:
    """Write an empty DunitFS v2 (gen=1, active slot 0), mirroring the kernel.

    Builds the whole metadata region [0..data_start) in memory: primary +
    backup superblocks, slot 0 (allocation bitmap with the metadata region
    marked used + an empty node table), slot 1 left zeroed. Byte-for-byte the
    image the kernel's `format()` produces, so its `load()` recovers it.
    """
    geom = _dunitfs_geometry(sectors)
    if sectors <= geom["data_start"]:
        raise RuntimeError("DunitFS partition is too small")

    # Slot 0: [allocation bitmap | node table]. Mark blocks [0..data_start) used
    # (LSB-first: byte[b // 8] |= 1 << (b % 8)); the node table stays all-zero.
    slot = bytearray(geom["slot_blocks"] * SECTOR_SIZE)
    for block in range(geom["data_start"]):
        slot[block // 8] |= 1 << (block % 8)
    slot_crc = zlib.crc32(bytes(slot)) & 0xFFFFFFFF

    meta = bytearray(geom["data_start"] * SECTOR_SIZE)
    slot0_off = geom["slot0_start"] * SECTOR_SIZE
    meta[slot0_off:slot0_off + len(slot)] = slot
    sb = _dunitfs_superblock(geom, 1, 0, slot_crc)
    meta[0:SECTOR_SIZE] = sb                       # primary superblock
    meta[SECTOR_SIZE:2 * SECTOR_SIZE] = sb         # backup superblock

    with path.open("r+b", buffering=0) as disk:
        disk.seek(start * SECTOR_SIZE)
        disk.write(meta)
        os.fsync(disk.fileno())


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("target", type=Path, help="disk image or whole block device")
    parser.add_argument("--image-size-mib", type=int, default=256)
    parser.add_argument("--config", type=Path, default=None)
    parser.add_argument("--profile", choices=("full", "dwm", "minimal"), default="full")
    parser.add_argument("--initrd-overlay", type=Path)
    parser.add_argument("--no-build", action="store_true")
    parser.add_argument("--esp-image-only", action="store_true")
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
    build_initrd(root, config, args.profile, args.initrd_overlay)
    if args.esp_image_only:
        if block_device:
            raise RuntimeError("ESP payload target must be a regular image file")
        build_esp_image(target, root, config, args.profile)
        print(f"[INSTALL] ESP payload ready: {target}")
        return 0
    prepare_target(target, args.image_size_mib, block_device)
    partition_disk(target)
    ranges = partition_ranges(target)
    set_partition_type_guid(target, 2, DUNIT_SYSTEM_TYPE_GUID)
    fat_image = format_esp(target, *ranges[1])
    copy_boot_files(root, fat_image, config, args.profile)
    format_dunitfs(target, *ranges[2])
    run([str(root / "limine/limine"), "bios-install", str(target)])
    print(f"[INSTALL] complete: {target}")
    print("[INSTALL] firmware support: BIOS and x86_64 UEFI")
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except (RuntimeError, subprocess.CalledProcessError, OSError) as error:
        print(f"[INSTALL] failed: {error}", file=sys.stderr)
        raise SystemExit(1)
