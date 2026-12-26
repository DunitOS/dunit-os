#!/usr/bin/env python3
"""Verify NVMe block I/O through the Minimal release on disposable QEMU media."""

import argparse
import hashlib
import json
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
from qemu_test import nvme_drive_arguments

ROOT = Path(__file__).resolve().parents[1]
BLOCKS = 2048
SEED = b"NVME-HOST-SEED"
WRITE_PATTERN = b"DUNIT-BLOCK-STORAGE-V1"


def nvme_device(image, block_size):
    return [f"--qemu-arg={argument}" for argument in nvme_drive_arguments(image, block_size)]


def run_minimal(workdir, arguments, build_image=False, iso=None, registered=True):
    command = [
        sys.executable, str(ROOT / "tools/qemu_test.py"),
        "--uefi", "--accel", "tcg", "--cpus", "4", "--qmp-transport", "stdio",
        "--workdir", str(workdir), "--boot-timeout", "180", "--timeout", "240",
        "--cmd-timeout", "40", "--post-boot-delay", "2", "--settle", "1.5",
        "--require-marker", "[TERM-007] Starting main loop",
        "--require-marker", "[NVME] verified BAR bytes=",
        "--require-marker", "stopped, master-off and admin pointers clear",
        "--forbid-marker", "[PANIC]", "--forbid-marker", "[USER-FAULT]",
        "--forbid-marker", "[NVME] DMA retained", "--forbid-marker", "PCI command cleanup unconfirmed",
    ]
    if registered:
        command += ["--require-marker", "[NVME] registered nvme0n1"]
    else:
        command += ["--forbid-marker", "[NVME] registered nvme0n1"]
    command += (
        ["--build", "--variant", "minimal"] if build_image
        else ["--iso", str(iso or ROOT / "build/dunit_minimal.iso")]
    )
    workdir.mkdir(parents=True, exist_ok=True)
    with (workdir / "result.json").open("wb") as output, (workdir / "harness.log").open("wb") as error:
        subprocess.run(command + ["--json"] + arguments, cwd=ROOT, stdout=output, stderr=error, check=True)
    result = json.loads((workdir / "result.json").read_text())
    if not result["ok"]:
        raise ValueError(f"incorrect harness result in {workdir}")
    return result


def check_case(workdir, block_size, build_image, iso=None):
    log_dir = workdir / str(block_size)
    log_dir.mkdir(parents=True, exist_ok=True)
    expected = bytearray(BLOCKS * block_size)
    expected[3 * block_size:3 * block_size + len(SEED)] = SEED
    expected[5 * block_size:7 * block_size] = b"\x5a" * (2 * block_size)

    with tempfile.TemporaryDirectory(prefix="nvme-", dir=log_dir) as scratch:
        image = Path(scratch) / "namespace.img"
        image.write_bytes(expected)
        original = hashlib.sha256(expected).hexdigest()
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
        ], build_image, iso)

        written = bytearray(block_size)
        written[:len(WRITE_PATTERN)] = WRITE_PATTERN
        written[32] = ord("5")
        expected[5 * block_size:6 * block_size] = written
        after = image.read_bytes()
        if after != expected:
            raise ValueError(f"{block_size}-byte namespace differs from the expected media contents")
        proof = {"logical_block_size": block_size, "bytes_compared": len(after),
                 "before_sha256": original, "after_sha256": hashlib.sha256(after).hexdigest(),
                 "expected_sha256": hashlib.sha256(expected).hexdigest(), "changed_lbas": [5]}
        (log_dir / "media-proof.json").write_text(json.dumps(proof, indent=2) + "\n")
        print(f"[NVME-HOST] {block_size}-byte sectors, only LBA 5 changed", flush=True)


def check_persistence(workdir, iso=None):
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
        ] + verify_file, iso=iso)
        run_minimal(workdir / "persist-read", device + [
            "--qemu-arg=-machine", "--qemu-arg=hpet=off",
            "--require-marker", "[CLOCK] source=pit",
            "--require-marker", mount_marker,
        ] + verify_file, iso=iso)
        print("[NVME-HOST] DunitFS remounted and file matched after a fresh boot", flush=True)


def check_unsupported_case(workdir, iso=None):
    # QEMU implements a 1 KiB LBA namespace, outside this driver's documented
    # 512/4096 support. Admin discovery really runs before rejecting it, so
    # cleanup must stop the controller and retire its previously published DMA.
    log_dir = workdir / "unsupported-1024"
    log_dir.mkdir(parents=True, exist_ok=True)
    original = bytearray(BLOCKS * 1024)
    original[3 * 1024:3 * 1024 + len(SEED)] = SEED
    with tempfile.TemporaryDirectory(prefix="nvme-unsupported-", dir=log_dir) as scratch:
        image = Path(scratch) / "namespace.img"
        image.write_bytes(original)
        result = run_minimal(log_dir, nvme_device(image, 1024) + [
            "--cmd", "blkread nvme0n1 3",
            "--require-marker", "no namespace with supported data geometry",
            "--require-marker", "[NVME] controller stopped; DMA retired",
            "--require-marker", "blkread: device not found",
        ], iso=iso, registered=False)
        if len(result["commands"]) != 1 or "blkread: device not found" not in result["commands"][0]["serial_output"]:
            raise ValueError("unsupported namespace must not publish a block device")
        after = image.read_bytes()
        if after != original:
            raise ValueError("unsupported namespace media changed")
        proof = {"logical_block_size": 1024, "bytes_compared": len(after),
                 "before_sha256": hashlib.sha256(original).hexdigest(), "after_sha256": hashlib.sha256(after).hexdigest(),
                 "changed_lbas": []}
        (log_dir / "media-proof.json").write_text(json.dumps(proof, indent=2) + "\n")
        print(f"[NVME-HOST] unsupported 1024-byte namespace not registered, DMA retired, {len(after)} bytes unchanged", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--reuse-image", action="store_true")
    parser.add_argument("--iso", type=Path, help="reuse a specific native bootable Minimal/test ISO")
    parser.add_argument("--claim-only", action="store_true", help="positive I/O and negative ownership cleanup, skip separate persistent filesystem test")
    parser.add_argument("--workdir", type=Path, default=ROOT / "build/nvme")
    args = parser.parse_args()
    iso = args.iso.resolve(strict=True) if args.iso else None
    for block_size in (512, 4096):
        check_case(args.workdir.resolve(), block_size, block_size == 512 and not (args.reuse_image or iso), iso)
    check_unsupported_case(args.workdir.resolve(), iso)
    if not args.claim_only:
        check_persistence(args.workdir.resolve(), iso)


if __name__ == "__main__":
    main()
