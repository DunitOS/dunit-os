#!/usr/bin/env python3
"""Verify explicit NVMe installation and installed UEFI boot on a QEMU image."""

import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile

from install_disk import prepare_target
from m6_suite import ROOT, compose
from qemu_test import DEFAULT_READY_MARKER
from test_nvme import nvme_device

LIVE = "m8_live_profile_markers.json"
INSTALLED = "m8_installed_profile_markers.json"
NO_SCRATCH = "[INSTALL-TEST] skipped: no scratch target"
INSTALL = "install.dunit nvme0n1"
NO_INSTALL_WRITES = ("[INSTALL-TEST] target=", "[INSTALL] ESP payload read-back verified",
                     "[INSTALL] transaction committed", "[INSTALL] rollback")
PERSIST_PATH = "/persist/nvme-install.txt"
PERSIST_CONTENT = "dunit-nvme-install-persist"


def run_case(log_dir, accel, source, profile, block_size, commands, required=(), forbidden=()):
    manifest = compose([profile])
    manifest["run"]["cmd"].extend(commands)
    for command, completion in commands.items():
        if completion:
            manifest["run"]["command_actions"][command] = [
                {"wait_marker": completion, "timeout": 90},
            ]
            manifest["required"].append(completion)
    manifest["required"].extend([
        "[BOOT] firmware=UEFI", "[NVME] registered nvme0n1",
        f"block_size={block_size} readonly=false", *required,
    ])
    manifest["forbidden"].extend([
        {"marker": "[USER-FAULT]", "after": DEFAULT_READY_MARKER},
        "[NVME] nvme0n1 offline", *forbidden,
    ])
    log_dir.mkdir()
    markers = log_dir / "markers.json"
    markers.write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
    subprocess.run([
        sys.executable, str(ROOT / "tools/qemu_test.py"),
        "--markers-file", str(markers), "--workdir", str(log_dir),
        "--uefi", "--accel", accel, "--cpus", "4", "--qmp-transport", "stdio",
        "--boot-timeout", "180", "--timeout", "330", "--cmd-timeout", "100",
        "--post-boot-delay", "3", "--settle", "3", *source,
    ], cwd=ROOT, check=True)


def sha256(path):
    with path.open("rb") as image:
        return hashlib.file_digest(image, "sha256").hexdigest()


def check_install(log_dir, accel, disk, reuse_image):
    prepare_target(disk, 256, False)
    blank_digest = sha256(disk)
    live = ["--iso", str(ROOT / "build/microkernel.iso")]
    run_case(
        log_dir / "confirmation", accel, (live if reuse_image else ["--build"]) + nvme_device(disk, 512),
        LIVE, 512, {INSTALL: "install.dunit: installation requires explicit --yes"},
        required=(NO_SCRATCH,), forbidden=NO_INSTALL_WRITES,
    )
    if sha256(disk) != blank_digest:
        raise RuntimeError("the NVMe image changed without explicit confirmation")

    run_case(
        log_dir / "4kn", accel, live + nvme_device(disk, 4096), LIVE, 4096,
        {f"{INSTALL} --yes": "installer requires a writable AHCI, VirtIO or NVMe disk with 512-byte sectors"},
        required=(NO_SCRATCH,), forbidden=NO_INSTALL_WRITES,
    )
    if sha256(disk) != blank_digest:
        raise RuntimeError("the NVMe image changed after the 4Kn installation attempt")
    print(f"[NVME-INSTALL] confirmation and 4Kn rejection preserved SHA-256 {blank_digest}", flush=True)

    run_case(
        log_dir / "install", accel, live + nvme_device(disk, 512), LIVE, 512,
        {
            f"{INSTALL} --yes": "Persistent filesystem mounted at /persist",
            f"echo {PERSIST_CONTENT} >{PERSIST_PATH}": None,
        },
        required=(NO_SCRATCH, "Installing Dunit OS to nvme0n1 (UEFI)...",
                  "[INSTALL] ESP payload read-back verified",
                  "[INSTALL] transaction committed root_start=", "Dunit OS installed successfully"),
        forbidden=("[INSTALL-TEST] target=", "[INSTALL] rollback", "install.dunit: ", "echo: "),
    )
    run_case(
        log_dir / "disk", accel, ["--disk", str(disk), "--disk-bus", "nvme"], INSTALLED, 512,
        {
            f"cat {PERSIST_PATH}": PERSIST_CONTENT,
            "exec /app/fsck_dunit": "[EXEC] /app/fsck_dunit returned code=0",
        },
        required=("[DUNITFS] auto-mounted nvme0n1 kind=system at /persist", "[fsck.dunit] verdict=clean"),
        forbidden=(*NO_INSTALL_WRITES, "cat: ", "[FSCK-CLI-TEST] FAIL"),
    )
    print("[NVME-INSTALL] UEFI disk boot, persisted contents and clean fsck verified", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--reuse-image", action="store_true", help="reuse the developer Terminal test ISO")
    parser.add_argument("--accel", choices=("tcg", "kvm"), default="tcg")
    parser.add_argument("--workdir", type=Path, default=ROOT / "build/nvme-install")
    args = parser.parse_args()
    workdir = args.workdir.resolve()
    workdir.mkdir(parents=True, exist_ok=True)
    log_dir = Path(tempfile.mkdtemp(prefix="run-", dir=workdir))
    print(f"[NVME-INSTALL] logs in {log_dir}", flush=True)
    with tempfile.TemporaryDirectory(prefix="scratch-", dir=log_dir) as scratch:
        check_install(log_dir, args.accel, Path(scratch) / "nvme.img", args.reuse_image)


if __name__ == "__main__":
    main()
