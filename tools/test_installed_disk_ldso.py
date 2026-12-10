#!/usr/bin/env python3
"""Run native musl executables and DSOs from DunitFS after a fresh disk boot."""

import argparse
import json
from pathlib import Path
import subprocess
import sys
import tempfile

from m6_suite import ROOT, compose


def run_phase(workdir: Path, contract: str, boot: list[str], firmware: str) -> int:
    workdir.mkdir()
    manifest = compose(["m8_installed_profile_markers.json", contract])
    markers = workdir / "markers.json"
    markers.write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
    return subprocess.run([
        sys.executable, str(ROOT / "tools/qemu_test.py"),
        "--markers-file", str(markers), "--config", manifest["run"]["config"],
        "--workdir", str(workdir), "--require-marker", f"[BOOT] firmware={firmware}",
        "--accel", "tcg", "--cpus", "4", "--qmp-transport", "stdio",
        "--boot-timeout", "180", "--cmd-timeout", "100", "--timeout", "330",
        "--post-boot-delay", "3", "--settle", "4", *boot,
    ], cwd=ROOT).returncode


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--workdir", type=Path, default=ROOT / "build/installed-disk-ldso")
    args = parser.parse_args()
    workdir = args.workdir.resolve()
    workdir.mkdir(parents=True, exist_ok=True)
    run_dir = Path(tempfile.mkdtemp(prefix="run-", dir=workdir))
    seed = run_dir / "seed"
    disk = seed / "dunit-test-disk.img"
    print(f"[DISK-LDSO] logs in {run_dir}", flush=True)
    try:
        status = run_phase(seed, "m6_disk_ldso_seed_markers.json", ["--build-disk"], "BIOS")
        if status:
            return status
        return run_phase(run_dir / "verify", "m6_disk_ldso_markers.json",
                         ["--disk", str(disk), "--uefi"], "UEFI")
    finally:
        disk.unlink(missing_ok=True)


if __name__ == "__main__":
    sys.exit(main())
