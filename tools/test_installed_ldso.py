#!/usr/bin/env python3
"""Verify the native musl loader from an installed disk under BIOS and UEFI."""

import argparse
import json
from pathlib import Path
import subprocess
import sys
import tempfile

from m6_suite import ROOT, compose


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--disk-bus", choices=("ahci", "virtio"), default="ahci")
    parser.add_argument("--workdir", type=Path, default=ROOT / "build/installed-ldso")
    args = parser.parse_args()

    workdir = args.workdir.resolve()
    workdir.mkdir(parents=True, exist_ok=True)
    run_dir = Path(tempfile.mkdtemp(prefix="run-", dir=workdir))
    bios = run_dir / "bios"
    disk = bios / "dunit-test-disk.img"
    manifest = compose(["m8_installed_profile_markers.json", "m6_ldso_markers.json"])
    device = "vd0" if args.disk_bus == "virtio" else "sda"
    manifest["required"].append(f"[DUNITFS] auto-mounted {device} kind=system at /persist")
    markers = run_dir / "contracts.json"
    markers.write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")

    command = [
        sys.executable, str(ROOT / "tools/qemu_test.py"),
        "--markers-file", str(markers), "--config", manifest["run"]["config"],
        "--disk-bus", args.disk_bus,
        "--accel", "tcg", "--cpus", "4", "--qmp-transport", "stdio",
        "--boot-timeout", "180", "--cmd-timeout", "90", "--timeout", "300",
        "--post-boot-delay", "3", "--settle", "4", "--qemu-arg=-snapshot",
    ]
    print(f"[INSTALLED-LDSO] BIOS and UEFI logs: {run_dir}", flush=True)
    try:
        bios_run = subprocess.run(command + [
            "--build-disk", "--workdir", str(bios),
            "--require-marker", "[BOOT] firmware=BIOS",
        ], cwd=ROOT)
        if bios_run.returncode:
            return bios_run.returncode
        return subprocess.run(command + [
            "--disk", str(disk), "--uefi", "--workdir", str(run_dir / "uefi"),
            "--require-marker", "[BOOT] firmware=UEFI",
        ], cwd=ROOT).returncode
    finally:
        disk.unlink(missing_ok=True)


if __name__ == "__main__":
    sys.exit(main())
