#!/usr/bin/env python3
"""Exercise opt-in Minimal System, Data and archive recovery on disposable QEMU disks."""

from __future__ import annotations

import argparse
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import zlib

from install_disk import (
    DUNIT_DATA_TYPE_GUID, DUNIT_SYSTEM_TYPE_GUID, SECTOR_SIZE,
    _dunitfs_geometry, _dunitfs_superblock, archive_entries, format_dunitfs, write_all,
    partition_disk, partition_ranges, prepare_target, set_partition_type_guid,
)
from pack_initrd import pack
from test_dunitfs_memory import SIZE_MIB, seed_empty_volume, sparse_snapshot


ROOT = Path(__file__).resolve().parents[1]
FAT_INITRD = "::/boot/initrd.img"
FAT_CONFIG = "::/boot/limine/limine.conf"
INSTALLED = "[DUNIT-ROOT] installed system=read-only data=/persist tmp=volatile"
RECOVERY = "[DUNIT-ROOT] recovery persist=volatile reason="
PROBE = "exec /app/root_probe"
SUCCESS = "[EXEC] /app/root_probe returned code=0"
DISK_APP = "[ROOT-PROBE] disk executable + unprivileged exec/spawn"
MEM_APP = "[ROOT-PROBE] init executable + unprivileged exec/spawn"
PERSIST_PROOF = "durable-data-partition-token"
VOLATILE_PROOF = "volatile-ram-file-token"


def run(*arguments):
    return subprocess.run(arguments, cwd=ROOT, check=True)


def copy_partition(source, destination, bounds):
    start, sectors = bounds
    with source.open("rb") as old, destination.open("r+b") as new:
        old.seek(start * SECTOR_SIZE)
        new.seek(start * SECTOR_SIZE)
        while sectors:
            count = min(sectors, 2048)
            chunk = old.read(count * SECTOR_SIZE)
            if len(chunk) != count * SECTOR_SIZE:
                raise RuntimeError("short source partition fixture")
            if chunk.count(0) != len(chunk):
                new.write(chunk)
            else:
                new.seek(len(chunk), 1)
            sectors -= count


def digest(image, partition):
    start, sectors = partition
    checksum = hashlib.sha256()
    with image.open("rb") as stream:
        stream.seek(start * SECTOR_SIZE)
        remaining = sectors * SECTOR_SIZE
        while remaining:
            content = stream.read(min(remaining, 1024 * 1024))
            if not content:
                raise RuntimeError("partition extends beyond disposable image")
            remaining -= len(content)
            checksum.update(content)
    return checksum.digest()


def make_probe(folder, child=False):
    name = "root_child" if child else "root_probe"
    obj = folder / f"{name}.o"
    elf = folder / name
    define = ["-DCHILD=1"] if child else []
    run("nasm", *define, "-f", "elf64", str(ROOT / "tools/disk_root_probe.asm"), "-o", str(obj))
    run("ld", "-m", "elf_x86_64", "-z", "noexecstack", "-o", str(elf), str(obj))
    return elf.read_bytes()


def seed_fixture(folder):
    disk = folder / "installed.img"
    run(sys.executable, str(ROOT / "tools/install_disk.py"), str(disk),
        "--profile", "minimal", "--disk-root", "--no-build",
        "--yes-i-know-this-erases-the-disk")
    parts = partition_ranges(disk)
    if set(parts) != {1, 2, 3}:
        raise RuntimeError("expected ESP, System and Data")
    # Use the packaged production archive, then put different test executable
    # bytes in each source. A VFS lookup or executable-source fallback cannot
    # accidentally print the expected marker from the other source.
    esp = f"{disk}@@{parts[1][0] * SECTOR_SIZE}"
    archive = folder / "archive.bin"
    run("mcopy", "-i", esp, FAT_INITRD, str(archive))
    entries = archive_entries(archive)
    program = make_probe(folder)
    if program.count(DISK_APP.encode()) != 1 or len(DISK_APP) != len(MEM_APP):
        raise RuntimeError("fixture executable marker layout changed")
    entries["/app/root_probe"] = program
    entries["/app/root_child"] = make_probe(folder, True)
    entries["/assets/root-origin"] = b"asset-from-system\n"
    format_dunitfs(disk, *parts[2], entries)
    entries["/app/root_probe"] = program.replace(DISK_APP.encode(), MEM_APP.encode())
    entries["/assets/root-origin"] = b"asset-from-memory\n"
    archive.write_bytes(pack(sorted(entries.items())))
    run("mcopy", "-o", "-i", esp, str(archive), FAT_INITRD)
    return disk, parts


def check_case(logdir, accel, disk, firmware, bus, mode, commands, extra=()):
    logdir.mkdir()
    fallback = mode != "installed"
    expected_app, bad_app = (MEM_APP, DISK_APP) if fallback else (DISK_APP, MEM_APP)
    results = [(PROBE, [expected_app, SUCCESS]), *commands]
    if len({command for command, _ in results}) != len(results):
        raise RuntimeError("guest command-action keys must be unique within a case")
    manifest = {
        "description": "M5 opt-in Minimal installed root and archive recovery",
        "run": {
            "config": "limine_minimal.conf",
            "cmd": [command for command, _ in results],
            "command_actions": {
                command: [{"wait_marker": marker, "timeout": 30} for marker in markers]
                for command, markers in results
            },
        },
        "required": [
            "[BOOT] initrd payload OK", "[BOOT] installer payload unavailable",
            "[BOOT] BIOS payload unavailable", f"[BOOT] firmware={firmware}",
            RECOVERY + mode if fallback else INSTALLED,
            *[marker for _, markers in results for marker in markers],
        ],
        "forbidden": [
            "[PANIC]", "[USER-FAULT]", "[DUNITFS] auto-mounted",
            "[BOOT] installer payload OK", "[BOOT] BIOS payload OK",
            "[EXEC] /app/root_probe returned code=1", bad_app,
            INSTALLED if fallback else RECOVERY,
        ],
    }
    manifest_path = logdir / "markers.json"
    manifest_path.write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
    run(sys.executable, str(ROOT / "tools/qemu_test.py"),
        "--markers-file", str(manifest_path), "--workdir", str(logdir),
        "--disk", str(disk), "--disk-bus", bus, "--accel", accel, "--cpus", "4",
        "--qmp-transport", "stdio", "--boot-timeout", "180", "--timeout", "345",
        "--cmd-timeout", "40", "--post-boot-delay", "3", "--settle", "2",
        *(["--uefi"] if firmware == "UEFI" else []), *extra)


def recovery_commands():
    return [
        ("cat /assets/root-origin", ["asset-from-memory"]),
        ("exec /app/fsck_dunit", ["[fsck.dunit] error: no Dunit partition or syscall failure (rc=-2)",
                                 "[EXEC] /app/fsck_dunit returned code=3"]),
        # Both commands address the same canonical path. Keep distinct
        # action keys so QEMU checks each output at its own command boundary.
        ("cat /persist/./marker", ["cat: file not found"]),
        ("echo recovery-ram-only > /persist/marker", []),
        ("cat /persist/marker", ["recovery-ram-only"]),
        ("blkread", ["Raw disk access requires a Live or default terminal"]),
    ]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--accel", choices=("tcg", "kvm"), default="tcg")
    parser.add_argument("--workdir", type=Path, default=ROOT / "build/installed-disk-root")
    args = parser.parse_args()
    args.workdir.mkdir(parents=True, exist_ok=True)
    logs = Path(tempfile.mkdtemp(prefix="run-", dir=args.workdir.resolve()))
    print(f"[DISK-ROOT] logs: {logs}", flush=True)
    with tempfile.TemporaryDirectory(prefix="images-", dir=logs) as temporary:
        folder = Path(temporary)
        disk, parts = seed_fixture(folder)
        system_before = digest(disk, parts[2])
        data_before = digest(disk, parts[3])
        check_case(logs / "bios-ahci", args.accel, disk, "BIOS", "ahci", "installed", [
            ("cat /assets/root-origin", ["asset-from-system"]),
            ("echo write-denied > /app/forbidden", ["echo: permission denied"]),
            ("echo " + PERSIST_PROOF + " > /persist/marker", []),
            ("cat /persist/marker", [PERSIST_PROOF]),
            ("echo " + VOLATILE_PROOF + " > /tmp/marker", []),
            ("cat /tmp/marker", [VOLATILE_PROOF]),
            ("blkread", ["Raw disk access requires a Live or default terminal"]),
        ])
        if system_before != digest(disk, parts[2]) or data_before == digest(disk, parts[3]):
            raise RuntimeError("expected System unchanged and Data written")
        data_after = digest(disk, parts[3])
        for firmware, bus in (("BIOS", "virtio"), ("UEFI", "ahci"), ("UEFI", "virtio")):
            check_case(logs / f"{firmware.lower()}-{bus}", args.accel, disk, firmware, bus,
                       "installed", [
                           ("cat /persist/marker", [PERSIST_PROOF]),
                           ("cat /tmp/marker", ["cat: file not found"]),
                           ("exec /app/fsck_dunit", ["[fsck.dunit] nodes: 1/1 ok",
                                                    "[EXEC] /app/fsck_dunit returned code=0"]),
                       ])
        if system_before != digest(disk, parts[2]) or data_after != digest(disk, parts[3]):
            raise RuntimeError("read-back boots changed a Dunit partition")

        # A separate, valid Dunit Data disk must NOT replace a missing/corrupt
        # component of the explicitly selected boot disk.
        decoy = folder / "decoy.img"
        prepare_target(decoy, 160, False)
        partition_disk(decoy)
        set_partition_type_guid(decoy, 2, DUNIT_DATA_TYPE_GUID)
        decoy_part = partition_ranges(decoy)[2]
        format_dunitfs(decoy, *decoy_part)
        decoy_before = digest(decoy, decoy_part)
        extra = ["--qemu-arg=-drive",
                 f"--qemu-arg=file={str(decoy).replace(',', ',,')},format=raw,if=none,id=decoy",
                 "--qemu-arg=-device", "--qemu-arg=virtio-blk-pci,drive=decoy,disable-modern=on"]
        invalid = folder / "invalid-system.img"
        shutil.copyfile(disk, invalid)
        format_dunitfs(invalid, *parts[2])
        check_case(logs / "empty-system", args.accel, invalid, "BIOS", "ahci",
                   "system-layout", recovery_commands(), extra)
        if data_after != digest(invalid, parts[3]) or decoy_before != digest(decoy, decoy_part):
            raise RuntimeError("automatic recovery wrote to a Data volume")

        invalid_data = folder / "invalid-data.img"
        shutil.copyfile(disk, invalid_data)
        with invalid_data.open("r+b") as output:
            output.seek(parts[3][0] * SECTOR_SIZE)
            output.write(bytes(2 * SECTOR_SIZE))
        damaged_before = digest(invalid_data, parts[3])
        check_case(logs / "damaged-data", args.accel, invalid_data, "UEFI", "ahci",
                   "data-filesystem", recovery_commands(), extra)
        if digest(invalid_data, parts[3]) != damaged_before or digest(decoy, decoy_part) != decoy_before:
            raise RuntimeError("automatic recovery changed damaged Data or an unrelated disk")

        # An empty Data volume whose reservation bitmap accidentally omitted
        # a metadata sector: CRCs are good, but the allocation state is not.
        invalid_bitmap = folder / "invalid-allocation.img"
        shutil.copyfile(disk, invalid_bitmap)
        format_dunitfs(invalid_bitmap, *parts[3])
        start, sectors = parts[3]
        geom = _dunitfs_geometry(sectors)
        slot_offset = (start + geom["slot0_start"]) * SECTOR_SIZE
        with invalid_bitmap.open("r+b", buffering=0) as output:
            output.seek(slot_offset)
            slot = bytearray(output.read(geom["slot_blocks"] * SECTOR_SIZE))
            if len(slot) != geom["slot_blocks"] * SECTOR_SIZE:
                raise RuntimeError("short Data allocation fixture")
            slot[0] &= ~1
            header = _dunitfs_superblock(geom, 1, 0, zlib.crc32(slot))
            output.seek(slot_offset)
            write_all(output, slot)
            output.seek(start * SECTOR_SIZE)
            write_all(output, header * 2)
        invalid_before = digest(invalid_bitmap, parts[3])
        check_case(logs / "data-allocation", args.accel, invalid_bitmap, "UEFI", "ahci",
                   "data-allocation", recovery_commands(), extra)
        if digest(invalid_bitmap, parts[3]) != invalid_before or digest(decoy, decoy_part) != decoy_before:
            raise RuntimeError("allocation recovery changed the rejected Data or unrelated disk")

        # Reuse the established sparse 2 TiB metadata-memory fixture shape
        # on Data, after successful System validation. No real device is used
        # and a failed Data allocation must leave the entire VFS on the archive.
        oversized = folder / "oversized-data.img"
        prepare_target(oversized, SIZE_MIB, False)
        partition_disk(oversized, True)
        set_partition_type_guid(oversized, 2, DUNIT_SYSTEM_TYPE_GUID)
        set_partition_type_guid(oversized, 3, DUNIT_DATA_TYPE_GUID)
        oversize_parts = partition_ranges(oversized)
        for part in (1, 2):
            if parts[part] != oversize_parts[part]:
                raise RuntimeError("unexpected sparse fixture ESP/System geometry")
            copy_partition(disk, oversized, parts[part])
        seed_empty_volume(oversized, *oversize_parts[3])
        oversize_before = sparse_snapshot(oversized)
        check_case(logs / "data-metadata-memory", args.accel, oversized, "UEFI", "ahci",
                   "data-metadata-memory", recovery_commands())
        if sparse_snapshot(oversized) != oversize_before:
            raise RuntimeError("resource recovery wrote to the sparse fixture")

        # Select the actual recovery stanza from the installed ESP. Do not
        # synthesize a distinct cmdline or add any modules via QEMU.
        explicit = folder / "explicit-recovery.img"
        shutil.copyfile(disk, explicit)
        esp = f"{explicit}@@{parts[1][0] * SECTOR_SIZE}"
        config = folder / "recovery.conf"
        run("mcopy", "-i", esp, FAT_CONFIG, str(config))
        header, marker, stanza = config.read_text(encoding="utf-8").partition(
            "/Dunit Minimal - Archive Recovery\n")
        if not marker or "dunit.root=recovery" not in stanza:
            raise RuntimeError("no packaged recovery entry")
        config.write_text(header.partition("/Dunit Minimal - Installed\n")[0]
                          + marker + stanza, encoding="utf-8")
        run("mcopy", "-o", "-i", esp, str(config), FAT_CONFIG)
        check_case(logs / "explicit-recovery", args.accel, explicit, "UEFI", "virtio",
                   "explicit-recovery", recovery_commands(), extra)
        if system_before != digest(explicit, parts[2]) or data_after != digest(explicit, parts[3]):
            raise RuntimeError("explicit recovery changed System or Data")
    print("[DISK-ROOT] firmware/bus, execution-source, storage and recovery matrix passed")


if __name__ == "__main__":
    main()
