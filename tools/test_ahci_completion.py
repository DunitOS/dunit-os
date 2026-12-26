#!/usr/bin/env python3
"""Exercise AHCI completion and offline behavior against disposable QEMU media."""

import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile

from qemu_test import fault_drive_arguments, write_error_config

ROOT = Path(__file__).resolve().parents[1]
SECTOR = 512
BLOCKS = 2048
SEED = b"AHCI-HOST-SEED"
WRITE = b"DUNIT-BLOCK-STORAGE-V1"


def digest(data):
    return hashlib.sha256(data).hexdigest()


def run_case(iso, workdir, fail=False):
    workdir.mkdir(parents=True, exist_ok=True)
    before = bytearray(BLOCKS * SECTOR)
    before[3 * SECTOR:3 * SECTOR + len(SEED)] = SEED
    before[5 * SECTOR:7 * SECTOR] = b"\x5a" * (2 * SECTOR)
    with tempfile.TemporaryDirectory(prefix="ahci-disposable-", dir=workdir) as folder:
        image = Path(folder) / "fixture.img"
        image.write_bytes(before)
        if fail:
            # Inject a real QEMU block-layer pre-write EIO once at exactly LBA 5.
            # Do not let the scratch data drive become the primary boot device.
            config = write_error_config(image, Path(folder), 5)
            args = fault_drive_arguments(image, config, "ahci")
            args[-1] = args[-1].replace(",bootindex=1", "")
        else:
            filename = str(image.resolve()).replace(",", ",,")
            args = ["-drive", f"file={filename},format=raw,if=none,id=dunit-ahci-fixture,cache=writeback",
                    "-device", "ide-hd,drive=dunit-ahci-fixture,bus=ide.0,werror=report"]
        # Test each command's own serial result, not a global stale marker.
        expected = [
            ("blkread sda 3", ("sda lba=3 bytes=512", SEED.decode())),
            ("blkwrite sda 5", ("[AHCI] disk offline after ATA task-file error",
                                  "[AHCI] port stopped; DMA retired", "blkwrite: I/O error")
             if fail else ("sda lba=5 written=512",)),
            ("blkread sda 5", ("blkread: I/O error",) if fail else ("sda lba=5 bytes=512", WRITE[:16].decode())),
        ]
        if fail:
            expected += [("blkwrite sda 6", ("blkwrite: I/O error",)),
                         ("blkread sda 3", ("blkread: I/O error",))]
        else:
            expected += [(f"blkread sda {BLOCKS - 1}", (f"sda lba={BLOCKS - 1} bytes=512",)),
                         (f"blkwrite sda {BLOCKS}", ("blkwrite: lba out of range",))]
        command = [sys.executable, str(ROOT / "tools/qemu_test.py"),
                   "--iso", str(iso), "--accel", "tcg", "--qmp-transport", "stdio",
                   "--workdir", str(workdir), "--boot-timeout", "180", "--timeout", "240",
                   "--cmd-timeout", "40", "--post-boot-delay", "1.5", "--settle", "1.5",
                   "--require-marker", "[TERM-007] Starting main loop",
                   "--require-marker", f"sectors={BLOCKS}",
                   "--require-marker", "[AHCI] verified ABAR bytes=",
                   "--require-marker", "reset, master-off and port pointers clear",
                   "--forbid-marker", "[PANIC]", "--forbid-marker", "[USER-FAULT]", "--json"]
        # OVMF clean lane and SeaBIOS fault lane cover both firmware paths.
        if not fail:
            command.append("--uefi")
            command += ["--forbid-marker", "[AHCI] disk offline", "--forbid-marker", "blkread: I/O error",
                        "--forbid-marker", "blkwrite: I/O error"]
        else:
            command += ["--require-marker", "[AHCI] disk offline after ATA task-file error",
                        "--require-marker", "[AHCI] port stopped; DMA retired",
                        "--forbid-marker", "DMA pages quarantined",
                        "--forbid-marker", "sda lba=5 written=", "--forbid-marker", "sda lba=6 written="]
        command += [f"--qemu-arg={arg}" for arg in args]
        for text, _ in expected:
            command += ["--cmd", text]
        result_file = workdir / "result.json"
        with result_file.open("wb") as output, (workdir / "harness.log").open("wb") as error:
            subprocess.run(command, cwd=ROOT, stdout=output, stderr=error, check=True)
        result = json.loads(result_file.read_text())
        if not result["ok"] or len(result["commands"]) != len(expected):
            raise ValueError(f"incorrect harness result in {result_file}")
        for record, (text, markers) in zip(result["commands"], expected):
            if record["command"] != text or record["timed_out"] or not all(m in record["serial_output"] for m in markers):
                raise ValueError(f"{text}: missing command-local evidence: {record}")
        want = bytearray(before)
        if not fail:
            written = bytearray(SECTOR)
            written[:len(WRITE)] = WRITE
            written[32] = ord("5")
            want[5 * SECTOR:6 * SECTOR] = written
        after = image.read_bytes()
        if after != want:
            raise ValueError(f"unexpected changes in complete {len(want)}-byte AHCI media")
        if fail:
            serial = Path(result["full_serial_log"]).read_text()
            if serial.count("[AHCI] disk offline after ATA task-file error") != 1:
                raise ValueError("AHCI error must permanently take the disk offline, not retry")
        report = {"firmware": "BIOS" if fail else "UEFI", "bytes_compared": len(after),
                  "before_sha256": digest(before), "after_sha256": digest(after),
                  "expected_sha256": digest(want), "changed_lbas": [] if fail else [5],
                  "iso_sha256": digest(iso.read_bytes()), "fault_lba": 5 if fail else None}
        (workdir / "media-proof.json").write_text(json.dumps(report, indent=2) + "\n")
        print(f"[AHCI-HOST] {report}", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--iso", type=Path, default=ROOT / "build/dunit_minimal.iso")
    parser.add_argument("--workdir", type=Path, default=ROOT / "build/ahci-completion")
    args = parser.parse_args()
    iso = args.iso.resolve(strict=True)
    run_case(iso, args.workdir.resolve() / "clean-uefi")
    run_case(iso, args.workdir.resolve() / "eio-bios", fail=True)


if __name__ == "__main__":
    main()
