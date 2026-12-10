#!/usr/bin/env python3
"""Verify DunitFS metadata allocation failure on disposable sparse images."""

import argparse
import errno
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import zlib

from install_disk import (
    DUNIT_SYSTEM_TYPE_GUID,
    ESP_START_MIB,
    SECTOR_SIZE,
    _dunitfs_geometry,
    _dunitfs_superblock,
    partition_disk,
    partition_ranges,
    prepare_target,
    set_partition_type_guid,
)
from m6_suite import ROOT, compose
from qemu_test import DEFAULT_READY_MARKER
from test_nvme import nvme_device


MIB = 1024 * 1024
SIZE_MIB = 2 * 1024 * 1024
SECTORS = SIZE_MIB * MIB // SECTOR_SIZE
OOM = "insufficient memory for DunitFS metadata"
HEAD_SEED = b"DUNIT-OOM-START"


def seed_install_target(path):
    with path.open("r+b") as disk:
        for offset, payload in (
            (0, HEAD_SEED),
            (ESP_START_MIB * MIB, b"DUNIT-OOM-ESP"),
            ((SECTORS - 1) * SECTOR_SIZE, b"DUNIT-OOM-TAIL"),
        ):
            disk.seek(offset)
            disk.write(payload)


def seed_empty_volume(path, start, sectors):
    geom = _dunitfs_geometry(sectors)
    full_bytes, extra_bits = divmod(geom["data_start"], 8)
    bitmap_prefix = b"\xff" * full_bytes
    if extra_bits:
        bitmap_prefix += bytes([(1 << extra_bits) - 1])

    # The untouched bitmap, node table and inactive slot are sparse zeros.
    remaining = geom["slot_blocks"] * SECTOR_SIZE - len(bitmap_prefix)
    zeros = bytes(MIB)
    crc = zlib.crc32(bitmap_prefix)
    while remaining:
        count = min(remaining, len(zeros))
        crc = zlib.crc32(zeros[:count], crc)
        remaining -= count
    superblock = _dunitfs_superblock(geom, 1, 0, crc)

    with path.open("r+b") as disk:
        disk.seek(start * SECTOR_SIZE)
        disk.write(superblock * 2)
        disk.seek((start + geom["slot0_start"]) * SECTOR_SIZE)
        disk.write(bitmap_prefix)


def sparse_snapshot(path):
    """Hash allocated data without reading the logical disk size."""
    stat = path.stat()
    extents = []
    remaining = 16 * MIB
    with path.open("rb") as disk:
        offset = 0
        while offset < stat.st_size:
            try:
                start = disk.seek(offset, os.SEEK_DATA)
            except OSError as error:
                if error.errno == errno.ENXIO:
                    break
                raise
            offset = disk.seek(start, os.SEEK_HOLE)
            length = offset - start
            if length > remaining:
                raise ValueError(f"too much allocated data in sparse fixture {path}")
            remaining -= length
            disk.seek(start)
            data = disk.read(length)
            if len(data) != length:
                raise ValueError(f"short read from sparse fixture {path}")
            extents.append((start, length, hashlib.sha256(data).hexdigest()))
    return {"size": stat.st_size, "extents": extents}


def run_case(log_dir, source, device, disk, disk_id, required, commands=()):
    manifest = compose(["m8_live_profile_markers.json"])
    manifest["required"].extend(["[BOOT] firmware=UEFI", *required])
    manifest["forbidden"].extend([
        {"marker": "[USER-FAULT]", "after": DEFAULT_READY_MARKER},
        "[INSTALL-TEST] target=", "[INSTALL] transaction committed", "[INSTALL] rollback",
        "[DUNITFS] auto-mounted", "[DUNITFS] degraded read-only mount",
    ])
    for command, outcomes in commands:
        manifest["run"]["cmd"].append(command)
        manifest["run"]["command_actions"][command] = [
            {"wait_marker": outcome, "timeout": 90} for outcome in outcomes
        ]
        manifest["required"].extend(outcomes)

    log_dir.mkdir()
    markers = log_dir / "markers.json"
    block_stats = log_dir / "block-stats.json"
    markers.write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
    before = sparse_snapshot(disk)
    subprocess.run([
        sys.executable, str(ROOT / "tools/qemu_test.py"),
        "--markers-file", str(markers), "--workdir", str(log_dir),
        "--block-stats-file", str(block_stats),
        "--uefi", "--accel", "tcg", "--cpus", "4", "--mem", "512M",
        "--qmp-transport", "stdio", "--boot-timeout", "180", "--timeout", "330",
        "--cmd-timeout", "100", "--post-boot-delay", "3", "--settle", "3",
        *source, *device,
    ], cwd=ROOT, check=True)
    after = sparse_snapshot(disk)
    (log_dir / "image-snapshot.json").write_text(
        json.dumps({"before": before, "after": after}, indent=2) + "\n", encoding="utf-8",
    )
    if before != after:
        raise RuntimeError(f"guest changed the sparse fixture {disk}")
    stats = json.loads(block_stats.read_text(encoding="utf-8"))
    start = device_counters(stats["before_commands"], disk_id)
    end = device_counters(stats["after_commands"], disk_id)
    if not end["rd_operations"]:
        raise RuntimeError(f"no QEMU reads completed for {disk_id}")
    if any(start[key] != end[key] for key in ("wr_operations", "wr_bytes")) or any(
        start.get(key, 0) != end.get(key, 0) for key in (
            "failed_wr_operations", "invalid_wr_operations", "unmap_operations", "unmap_bytes",
        )
    ):
        raise RuntimeError(f"QEMU reported command-phase writes or discards for {disk_id}")
    print(f"[DUNITFS-MEMORY] {log_dir.name}: image matched, command-phase writes=0", flush=True)


def device_counters(devices, disk_id):
    matches = [row["stats"] for row in devices if row.get("device") == disk_id]
    if len(matches) != 1:
        raise RuntimeError(f"missing unique QEMU counters for {disk_id}")
    return matches[0]


def check_memory(log_dir, scratch, reuse_image):
    live = ["--iso", str(ROOT / "build/microkernel.iso")]
    nvme = ("[NVME] registered nvme0n1", f"blocks={SECTORS} block_size=512 readonly=false")
    disk = scratch / "install.img"
    prepare_target(disk, SIZE_MIB, False)
    seed_install_target(disk)
    run_case(
        log_dir / "install", live if reuse_image else ["--build"], nvme_device(disk, SECTOR_SIZE),
        disk, "nvm", (*nvme, "[INSTALL-TEST] skipped: no scratch target"),
        (("install.dunit nvme0n1 --yes", (f"install.dunit: {OOM}",)),
         ("blkread nvme0n1 0", ("nvme0n1 lba=0 bytes=512", HEAD_SEED.decode()))),
    )

    disk = scratch / "volume.img"
    prepare_target(disk, SIZE_MIB, False)
    partition_disk(disk)
    start, sectors = partition_ranges(disk)[2]
    set_partition_type_guid(disk, 2, DUNIT_SYSTEM_TYPE_GUID)
    seed_empty_volume(disk, start, sectors)
    fsck_error = "[fsck.dunit] error: no Dunit partition or syscall failure (rc=-12)"
    run_case(
        log_dir / "nvme-volume", live, nvme_device(disk, SECTOR_SIZE), disk, "nvm",
        (*nvme, f"[DUNITFS] auto-mount failed on nvme0n1: {OOM}",
         "[DUNITFS-V2] smoke skipped: no Dunit partition"),
        (("exec /app/fsck_dunit", (fsck_error, "[EXEC] /app/fsck_dunit returned code=3",
                                   "[PROCESS-RUN] VFS handles clean")),),
    )

    # The boot smoke runs before NVMe discovery. AHCI makes the same fixture
    # available to it, exercising the allocation failure in that entry point.
    filename = str(disk).replace(",", ",,")
    ahci = ["--qemu-arg=-drive", f"--qemu-arg=file={filename},format=raw,if=ide,id=oom-disk"]
    run_case(
        log_dir / "ahci-smoke", live, ahci, disk, "oom-disk",
        (f"[DUNITFS-V2] smoke skipped: {OOM}", f"[DUNITFS] auto-mount failed on sda: {OOM}"),
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--reuse-image", action="store_true", help="reuse the developer Terminal test ISO")
    parser.add_argument("--workdir", type=Path, default=ROOT / "build/dunitfs-memory")
    args = parser.parse_args()
    workdir = args.workdir.resolve()
    workdir.mkdir(parents=True, exist_ok=True)
    log_dir = Path(tempfile.mkdtemp(prefix="run-", dir=workdir))
    print(f"[DUNITFS-MEMORY] logs in {log_dir}", flush=True)
    with tempfile.TemporaryDirectory(prefix="scratch-", dir=log_dir) as scratch:
        check_memory(log_dir, Path(scratch), args.reuse_image)


if __name__ == "__main__":
    main()
