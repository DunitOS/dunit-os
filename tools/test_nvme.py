#!/usr/bin/env python3
"""Verify NVMe block I/O through the Minimal release on disposable QEMU media."""

import argparse
from pathlib import Path
import subprocess
import sys
import tempfile

from install_disk import (
    DUNIT_SYSTEM_TYPE_GUID,
    MIN_DISK_MIB,
    format_dunitfs,
    partition_disk,
    partition_ranges,
    prepare_target,
    set_partition_type_guid,
)

ROOT = Path(__file__).resolve().parents[1]
BLOCKS = 2048
SEED = b"NVME-HOST-SEED"
WRITE_PATTERN = b"DUNIT-BLOCK-STORAGE-V1"


def nvme_device(image, block_size):
    return [
        "--qemu-arg=-drive",
        f"--qemu-arg=file={str(image).replace(',', ',,')},format=raw,if=none,id=nvm",
        "--qemu-arg=-device", "--qemu-arg=nvme,id=nvme0,serial=DUNIT0001",
        "--qemu-arg=-device",
        f"--qemu-arg=nvme-ns,bus=nvme0,drive=nvm,nsid=1,"
        f"logical_block_size={block_size},physical_block_size=4096",
    ]


def run_minimal(workdir, arguments, build_image=False):
    command = [
        sys.executable, str(ROOT / "tools/qemu_test.py"),
        "--uefi", "--accel", "tcg", "--cpus", "4", "--qmp-transport", "stdio",
        "--workdir", str(workdir), "--boot-timeout", "180", "--timeout", "240",
        "--cmd-timeout", "40", "--post-boot-delay", "2", "--settle", "1.5",
        "--require-marker", "[TERM-007] Starting main loop",
        "--require-marker", "[NVME] registered nvme0n1",
        "--forbid-marker", "[PANIC]", "--forbid-marker", "[USER-FAULT]",
    ]
    command += (
        ["--build", "--variant", "minimal"] if build_image
        else ["--iso", "build/dunit_minimal.iso"]
    )
    subprocess.run(command + arguments, cwd=ROOT, check=True)


def check_case(workdir, block_size, build_image):
    log_dir = workdir / str(block_size)
    log_dir.mkdir(parents=True, exist_ok=True)
    expected = bytearray(BLOCKS * block_size)
    expected[3 * block_size:3 * block_size + len(SEED)] = SEED
    expected[5 * block_size:7 * block_size] = b"\x5a" * (2 * block_size)

    with tempfile.TemporaryDirectory(prefix="nvme-", dir=log_dir) as scratch:
        image = Path(scratch) / "namespace.img"
        image.write_bytes(expected)
        run_minimal(log_dir, nvme_device(image, block_size) + [
            "--cmd", "blk",
            "--cmd", "blkread nvme0n1 3",
            "--cmd", "blkwrite nvme0n1 5",
            "--cmd", "blkread nvme0n1 5",
            "--cmd", f"blkread nvme0n1 {BLOCKS - 1}",
            "--cmd", f"blkwrite nvme0n1 {BLOCKS}",
            "--require-marker", f"nvme0n1 lba=3 bytes={block_size}",
            "--require-marker", SEED.decode(),
            "--require-marker", f"nvme0n1 lba=5 written={block_size}",
            "--require-marker", f"nvme0n1 lba=5 bytes={block_size}",
            "--require-marker", WRITE_PATTERN[:16].decode(),
            "--require-marker", f"nvme0n1 lba={BLOCKS - 1} bytes={block_size}",
            "--require-marker", "blkwrite: lba out of range",
            "--forbid-marker", "blkread: ", "--forbid-marker", "blkwrite: I/O error",
        ], build_image)

        written = bytearray(block_size)
        written[:len(WRITE_PATTERN)] = WRITE_PATTERN
        written[32] = ord("5")
        expected[5 * block_size:6 * block_size] = written
        if image.read_bytes() != expected:
            raise ValueError(f"{block_size}-byte namespace differs from the expected media contents")
        print(f"[NVME-HOST] {block_size}-byte sectors, only LBA 5 changed", flush=True)


def check_persistence(workdir):
    with tempfile.TemporaryDirectory(prefix="nvme-gpt-", dir=workdir) as scratch:
        image = Path(scratch) / "persist.img"
        prepare_target(image, MIN_DISK_MIB, False)
        partition_disk(image)
        start, size = partition_ranges(image)[2]
        set_partition_type_guid(image, 2, DUNIT_SYSTEM_TYPE_GUID)
        format_dunitfs(image, start, size)

        mount_marker = "[DUNITFS] auto-mounted nvme0n1 kind=system at /persist"
        device = nvme_device(image, 512)
        verify_file = ["--cmd", "cat /persist/nvme.txt", "--require-marker", "nvme-ok"]
        run_minimal(workdir / "persist-write", device + [
            "--settle", "3",
            "--cmd", "echo nvme-ok >/persist/nvme.txt",
            "--require-marker", mount_marker,
        ] + verify_file)
        run_minimal(workdir / "persist-read", device + [
            "--qemu-arg=-machine", "--qemu-arg=hpet=off",
            "--require-marker", "[CLOCK] source=pit",
            "--require-marker", mount_marker,
        ] + verify_file)
        print("[NVME-HOST] DunitFS remounted and file matched after a fresh boot", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--reuse-image", action="store_true")
    parser.add_argument("--workdir", type=Path, default=ROOT / "build/nvme")
    args = parser.parse_args()
    for block_size in (512, 4096):
        check_case(args.workdir.resolve(), block_size, block_size == 512 and not args.reuse_image)
    check_persistence(args.workdir.resolve())


if __name__ == "__main__":
    main()
