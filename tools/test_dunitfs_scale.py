#!/usr/bin/env python3
"""Exercise opt-in DunitFS v3 Data at 1,000 files on disposable installed Minimal images.

Build the regular Minimal artifacts first with qemu_test.py --build --variant minimal.
By default run a single BIOS/AHCI lane. --matrix qualifies each firmware/bus pair on
an independently seeded image. Two guest resets are checked by QMP; fresh QEMU
processes then read the same image. This is not a hard-power-loss test.
"""

from __future__ import annotations

import argparse
import json
import os
from pathlib import Path
import shlex
import stat
import struct
import subprocess
import sys
import tempfile
import time

from install_disk import SECTOR_SIZE, archive_entries, format_dunitfs, partition_ranges
from test_installed_disk_root import FAT_INITRD, INSTALLED, RECOVERY, digest


ROOT = Path(__file__).resolve().parents[1]
GUEST = "dunitfs_scale_guest"
GUEST_SOURCE = f"tools/{GUEST}.c"
EXEC = f"exec /app/{GUEST}"
EXIT_OK = f"[EXEC] /app/{GUEST} returned code=0"
MARK = "[DUNITFS-SCALE] "
FSYNCED = MARK + "progress fsynced=1000"
CONFIG_VERIFIED = MARK + "config.toml payload verified"
INITIAL = MARK + "initial children=1000 ordinary+capability all-content"
FULL = MARK + "capacity nodes=1024 path+mkdir+capability ENOSPC"
SEEDED = MARK + "seeded children=1023 rename+unlink+reuse ordinary+capability all-content"
READ_BACK = MARK + "read-back children=1023 rename+unlink+reuse ordinary+capability all-content"
LANES = ("bios-ahci", "bios-virtio", "uefi-ahci", "uefi-virtio")
BOOT_TIMEOUT = 180


def run(*command):
    subprocess.run(command, cwd=ROOT, check=True)


def compile_guest(folder):
    program = folder / GUEST
    run(*shlex.split(os.environ.get("CC", "cc")), "-m64", "-std=c11", "-O2", "-Wall", "-Wextra",
        "-Werror", "-ffreestanding", "-fno-pie", "-fno-stack-protector", "-mno-red-zone",
        "-static", "-nostdlib", "-no-pie", "-Wl,-z,noexecstack", "-Wl,--build-id=none",
        "-I", "abi/include", GUEST_SOURCE, "-o", str(program))
    run(sys.executable, "tools/check_userspace_elf.py", str(program))
    return program


def check_versions(disk, parts):
    """Assert both initial header copies have the expected per-role format and capacity."""
    with disk.open("rb") as image:
        for part, magic, version, nodes in ((2, b"DUNITFS2", 2, 64), (3, b"DUNITFS3", 3, 1024)):
            start, sectors = parts[part]
            for copy in range(2):
                image.seek((start + copy) * SECTOR_SIZE)
                header = image.read(SECTOR_SIZE)
                if (len(header) != SECTOR_SIZE or header[:8] != magic
                        or struct.unpack_from("<IIQ", header, 8) != (version, SECTOR_SIZE, sectors)
                        or struct.unpack_from("<I", header, 36) != (nodes,)):
                    raise RuntimeError(f"partition {part} header {copy}: expected {magic!r}, {nodes} nodes")


def fixture(folder, program):
    # The test accepts no input disk. Pre-create a fresh, private regular file
    # exclusively; never pass a host device or an existing image to the installer.
    disk = folder / "installed.img"
    with disk.open("xb"):
        pass
    if not stat.S_ISREG(disk.lstat().st_mode):
        raise RuntimeError("scale fixture is not a regular file")
    run(sys.executable, "tools/install_disk.py", str(disk), "--profile", "minimal", "--disk-root",
        "--data-fs-version", "3", "--no-build", "--yes-i-know-this-erases-the-disk")
    if not stat.S_ISREG(disk.lstat().st_mode):
        raise RuntimeError("installer did not publish a regular image")
    parts = partition_ranges(disk)
    if set(parts) != {1, 2, 3}:
        raise RuntimeError("expected ESP, System and Data partitions")
    check_versions(disk, parts)

    archive = folder / "archive.bin"
    data_before = digest(disk, parts[3])
    esp = f"{disk}@@{parts[1][0] * SECTOR_SIZE}"
    run("mcopy", "-i", esp, FAT_INITRD, str(archive))
    entries = archive_entries(archive)
    app = f"/app/{GUEST}"
    if app in entries:
        raise RuntimeError("test program unexpectedly packaged in the production archive")
    entries[app] = program.read_bytes()
    # Overlay only the disposable System v2 partition; leave the production
    # recovery archive and freshly formatted Data untouched. A recovery boot
    # cannot produce successful guest markers from an initrd program.
    format_dunitfs(disk, *parts[2], entries)
    check_versions(disk, parts)
    if data_before != digest(disk, parts[3]):
        raise RuntimeError("System fixture unexpectedly altered Data")
    return disk, parts


def marker(text, source, claim):
    return {"marker": text, "source": source, "claim": claim}


def check_case(logdir, accel, lane, disk, stage, budget):
    logdir.mkdir()
    firmware, bus = lane.split("-")
    required = [
        f"[BOOT] firmware={firmware.upper()}", "[BOOT] initrd payload OK",
        "[BOOT] installer payload unavailable", "[BOOT] BIOS payload unavailable",
        marker("[TERM-007] Starting main loop", "kernel/src/lib.rs", "terminal ready"),
        marker(INSTALLED, "kernel/src/drivers/mod.rs", "installed System and Data are mounted"),
    ]
    forbidden = [
        "[PANIC]", "[USER-FAULT]", RECOVERY, "[DUNITFS] auto-mounted",
        "[DUNITFS] degraded read-only mount", "[BOOT] installer payload OK", "[BOOT] BIOS payload OK",
        MARK + "FAIL", f"[EXEC] /app/{GUEST} returned code=1", f"[EXEC] /app/{GUEST} returned code=2",
    ]
    config = {"config": "limine_minimal.conf"}
    qmp_stats = []
    if stage == "reset":
        # A VM-stopping command has its own run and must yield the guest-reset
        # event; the next process uses the same image, not a copied snapshot.
        config.update(cmd=["reboot"], guest_shutdown="guest-reset")
        required.append(marker("[POWER] reboot requested", "kernel/src/power.rs",
                               "guest requested reset"))
        forbidden.append("[POWER] reboot FAILED")
    else:
        workload = f"{EXEC} {stage}"
        # Wait for the process to exit, not for success itself, so a failed
        # guest assertion needn't burn the entire seed time budget. Required
        # markers still demand its successful exit and every acceptance fact.
        commands = {workload: f"[EXEC] /app/{GUEST} returned code="}
        outcomes = [FSYNCED, INITIAL, FULL, SEEDED] if stage == "seed" else [READ_BACK, CONFIG_VERIFIED]
        required.extend(marker(text, GUEST_SOURCE, "guest verified file state") for text in outcomes)
        required.append(EXIT_OK)
        if stage == "verify":
            commands["exec /app/fsck_dunit"] = "[EXEC] /app/fsck_dunit returned code="
            required.extend(["[fsck.dunit] nodes: 1024/1024 ok", "[fsck.dunit] verdict=clean",
                             "[EXEC] /app/fsck_dunit returned code=0"])
        config.update(cmd=list(commands), command_actions={
            command: [{"wait_marker": text, "timeout": budget}]
            for command, text in commands.items()
        })
        qmp_stats = ["--block-stats-file", str(logdir / "block-stats.json")]
    path = logdir / "markers.json"
    path.write_text(json.dumps({
        "description": f"M5 DunitFS v3 scale: {lane} {stage}", "run": config,
        "required": required, "forbidden": forbidden,
    }, indent=2) + "\n", encoding="utf-8")
    deadline = BOOT_TIMEOUT + budget + 30
    started = time.monotonic()
    subprocess.run([
        sys.executable, "tools/qemu_test.py", "--markers-file", str(path), "--workdir", str(logdir),
        "--disk", str(disk), "--disk-bus", bus, "--accel", accel, "--cpus", "4",
        "--qmp-transport", "stdio", "--boot-timeout", str(BOOT_TIMEOUT), "--timeout", str(deadline),
        "--cmd-timeout", str(budget), "--post-boot-delay", "3", "--settle", "2", *qmp_stats,
        *(["--uefi"] if firmware == "uefi" else []),
    ], cwd=ROOT, check=True, timeout=deadline + 30)
    return round(time.monotonic() - started, 3)


def run_lane(logdir, program, accel, lane, seed_timeout):
    logdir.mkdir()
    print(f"{MARK}{lane}: logs={logdir}", flush=True)
    seconds = {}
    with tempfile.TemporaryDirectory(prefix="image-", dir=logdir) as temporary:
        disk, parts = fixture(Path(temporary), program)
        system = digest(disk, parts[2])
        empty_data = digest(disk, parts[3])
        seconds["seed"] = check_case(logdir / "seed", accel, lane, disk, "seed", seed_timeout)
        seeded_data = digest(disk, parts[3])
        if digest(disk, parts[2]) != system or seeded_data == empty_data:
            raise RuntimeError("the seed must change Data but not System")
        for cycle in (1, 2):
            reset = f"reset-{cycle}"
            read = f"read-{cycle}"
            seconds[reset] = check_case(logdir / reset, accel, lane, disk, "reset", 30)
            if digest(disk, parts[2]) != system or digest(disk, parts[3]) != seeded_data:
                raise RuntimeError(f"{reset} changed a protected fixture partition")
            seconds[read] = check_case(logdir / read, accel, lane, disk, "verify", 90)
            if digest(disk, parts[2]) != system or digest(disk, parts[3]) != seeded_data:
                raise RuntimeError(f"{read} changed a Dunit partition during read-back")
        check_versions(disk, parts)
    summary = {
        "lane": lane, "accel": accel, "guest_resets": 2, "wall_seconds_including_boot": seconds,
        "system_sha256_unchanged": system.hex(), "empty_data_sha256": empty_data.hex(),
        "seeded_data_sha256_unchanged_after_two_resets": seeded_data.hex(),
    }
    (logdir / "summary.json").write_text(json.dumps(summary, indent=2) + "\n", encoding="utf-8")
    print(f"{MARK}{lane}: seed {seconds['seed']:.2f}s including boot; two resets and read-backs passed; "
          "System unchanged", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--workdir", type=Path, default=ROOT / "build/dunitfs-scale")
    parser.add_argument("--accel", choices=("tcg", "kvm"), default="tcg")
    parser.add_argument("--seed-timeout", type=int, default=900, metavar="SECONDS",
                        help="command budget for 1000 fsyncs and storage assertions (default: 900)")
    lanes = parser.add_mutually_exclusive_group()
    lanes.add_argument("--lane", choices=LANES, action="append", help="repeat to select multiple lanes")
    lanes.add_argument("--matrix", action="store_true", help="exercise all four independent lanes")
    parser.add_argument("--compile-only", action="store_true", help="validate the probe without running QEMU")
    args = parser.parse_args()
    if args.seed_timeout < 1:
        parser.error("--seed-timeout must be positive")
    if args.lane and len(set(args.lane)) != len(args.lane):
        parser.error("do not repeat a lane")
    workdir = args.workdir.resolve()
    if workdir.is_relative_to("/dev"):
        parser.error("--workdir must not be under /dev")
    workdir.mkdir(parents=True, exist_ok=True)
    logs = Path(tempfile.mkdtemp(prefix="run-", dir=workdir))
    print(f"{MARK}logs={logs}", flush=True)
    program = compile_guest(logs)
    if not args.compile_only:
        for lane in LANES if args.matrix else args.lane or LANES[:1]:
            run_lane(logs / lane, program, args.accel, lane, args.seed_timeout)


if __name__ == "__main__":
    main()
