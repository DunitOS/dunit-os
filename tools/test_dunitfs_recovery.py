#!/usr/bin/env python3
"""Exercise v3 metadata recovery after a deterministic emulated storage write error.

Build Minimal first with qemu_test.py --build --variant minimal. Each lane uses
only freshly created regular images, a fault-free control, and one-shot EIO at
an exact checked sector for each case. Re-open the same image with injection off.
This tests returned pre-write EIO, not host power loss or payload atomicity.
"""

from __future__ import annotations

import argparse
from dataclasses import dataclass
import json
import os
from pathlib import Path
import shlex
import shutil
import stat
import struct
import sys
import tempfile
import zlib

from install_disk import SECTOR_SIZE, archive_entries, format_dunitfs, partition_ranges
from test_installed_disk_root import FAT_INITRD, INSTALLED, RECOVERY, digest, run

ROOT = Path(__file__).resolve().parents[1]
GUEST = "dunitfs_recovery_guest"
SOURCE = f"tools/{GUEST}.c"
MARK = "[DUNITFS-RECOVERY] "
LANES = ("bios-ahci", "uefi-virtio")
STAGES = ("inactive-slot", "first-header", "mirror-header")
BOOT_PREFIX_SIZE = 4096
BOOT_WRITE_BYTES = {"bios-ahci": SECTOR_SIZE, "uefi-virtio": BOOT_PREFIX_SIZE}
WRITE_COUNTERS = ("wr_operations", "wr_bytes", "wr_highest_offset", "wr_merged",
                  "failed_wr_operations", "invalid_wr_operations",
                  "unmap_operations", "unmap_bytes", "failed_unmap_operations", "invalid_unmap_operations")
OLD = MARK + "old tree exact; both payloads unchanged"
NEW = MARK + "new tree exact; both payloads unchanged"


@dataclass(frozen=True)
class Header:
    raw: bytes
    generation: int
    active: int
    slot_blocks: int
    starts: tuple[int, int]
    slot_crc: int

    @classmethod
    def read(cls, stream, part, index):
        start, sectors = part
        stream.seek((start + index) * SECTOR_SIZE)
        raw = stream.read(SECTOR_SIZE)
        if (len(raw) != SECTOR_SIZE or raw[:8] != b"DUNITFS3"
                or struct.unpack_from("<IIQ", raw, 8) != (3, SECTOR_SIZE, sectors)
                or struct.unpack_from("<I", raw, 36) != (1024,)
                or zlib.crc32(raw[:-4]) != struct.unpack_from("<I", raw, SECTOR_SIZE - 4)[0]):
            raise RuntimeError(f"bad v3 Data header {index}")
        generation, active = struct.unpack_from("<QI", raw, 24)
        slots, = struct.unpack_from("<I", raw, 48)
        slot0, slot1, data_start = struct.unpack_from("<QQQ", raw, 64)
        checksum, = struct.unpack_from("<I", raw, 88)
        if (not generation or active not in (0, 1) or slots < 3 or slot0 != 2
                or slot1 != slot0 + slots or data_start != slot1 + slots or data_start >= sectors):
            raise RuntimeError(f"bad v3 Data geometry in header {index}")
        return cls(raw, generation, active, slots, (slot0, slot1), checksum)

    def bounds(self, part, slot=None):
        return part[0] + self.starts[self.active if slot is None else slot], self.slot_blocks

    def same_geometry(self, other):
        return (self.slot_blocks, self.starts) == (other.slot_blocks, other.starts)


def headers(disk, part):
    with disk.open("rb") as stream:
        return Header.read(stream, part, 0), Header.read(stream, part, 1)


def assert_slot_crc(disk, part, header):
    start, sectors = header.bounds(part)
    checksum = 0
    with disk.open("rb") as stream:
        stream.seek(start * SECTOR_SIZE)
        remaining = sectors * SECTOR_SIZE
        while remaining:
            data = stream.read(min(remaining, 1024 * 1024))
            if not data:
                raise RuntimeError("Data slot extends past the regular image")
            checksum = zlib.crc32(data, checksum)
            remaining -= len(data)
    if checksum != header.slot_crc:
        raise RuntimeError("unexpected Data checkpoint CRC after simulated I/O error")


def compile_guest(folder):
    program = folder / GUEST
    run(*shlex.split(os.environ.get("CC", "cc")), "-m64", "-std=c11", "-O2", "-Wall", "-Wextra",
        "-Werror", "-ffreestanding", "-fno-pie", "-fno-stack-protector", "-mno-red-zone",
        "-static", "-nostdlib", "-no-pie", "-Wl,-z,noexecstack", "-Wl,--build-id=none",
        "-I", "abi/include", SOURCE, "-o", str(program))
    run(sys.executable, "tools/check_userspace_elf.py", str(program))
    return program


def create_image(folder, app):
    image = folder / "seed.img"
    with image.open("xb"):
        pass
    run(sys.executable, "tools/install_disk.py", str(image), "--profile", "minimal", "--disk-root",
        "--data-fs-version", "3", "--no-build", "--yes-i-know-this-erases-the-disk")
    regular_image(image)
    parts = partition_ranges(image)
    if set(parts) != {1, 2, 3}:
        raise RuntimeError("expected ESP, System and Data")
    untouched = digest(image, parts[3])
    archive = folder / "archive.bin"
    run("mcopy", "-i", f"{image}@@{parts[1][0] * SECTOR_SIZE}", FAT_INITRD, str(archive))
    payload = archive_entries(archive)
    if f"/app/{GUEST}" in payload:
        raise RuntimeError("recovery probe must not ship in production Minimal")
    payload[f"/app/{GUEST}"] = app.read_bytes()
    format_dunitfs(image, *parts[2], payload)
    if digest(image, parts[3]) != untouched:
        raise RuntimeError("System overlay touched the freshly provisioned Data")
    return image, parts[2], parts[3]


def regular_image(path):
    if not stat.S_ISREG(path.lstat().st_mode) or path.resolve().is_relative_to("/dev"):
        raise RuntimeError("expected a private regular fixture image, not a device or symlink")


def drive_samples(stats, selector, name, counters):
    report = json.loads(stats.read_text(encoding="utf-8"))
    samples = []
    for phase in ("before_commands", "after_commands"):
        rows = [row for row in report[phase] if row.get(selector) == name]
        if len(rows) != 1:
            raise RuntimeError(f"expected one QMP boot disk ({name}) in {phase}")
        values = {key: rows[0]["stats"].get(key) for key in counters}
        if any(type(value) is not int or value < 0 for value in values.values()):
            raise RuntimeError(f"missing or invalid QMP counter for {name} in {phase}: {values}")
        samples.append(values)
    return samples


def readback_prefix_write(stats, lane, protected_partitions):
    if len(protected_partitions) != 2 or any(
            start * SECTOR_SIZE < BOOT_PREFIX_SIZE or sectors < 1
            for start, sectors in protected_partitions):
        raise RuntimeError("read-back must protect bounded System and Data partitions beyond the boot prefix")
    device = "ide0-hd0" if lane == "bios-ahci" else "dunitboot"
    before, after = drive_samples(stats, "device", device, WRITE_COUNTERS)
    if before != after:
        raise RuntimeError(f"read-only recovery performed writes/discards on {device}: {before} -> {after}")
    if not any(before.values()):
        return 0
    # QMP wr_highest_offset is the exclusive byte end. Exactly one unmerged
    # write with bytes == end is a contiguous prefix write starting at LBA0.
    # The only tolerated sizes are the observed per-lane envelopes. The image
    # check below separately requires the entire 4 KiB prefix to be identical.
    allowed_size = BOOT_WRITE_BYTES[lane]
    allowed = dict.fromkeys(WRITE_COUNTERS, 0)
    allowed.update(wr_operations=1, wr_bytes=allowed_size, wr_highest_offset=allowed_size)
    if before != allowed:
        raise RuntimeError(f"unexpected boot-time write/discard traffic on {device}: {before}")
    return allowed_size


def boot_metadata(image):
    """Snapshot the raw prefix and both declared GPT headers and entry arrays."""
    size = image.stat().st_size
    if size < 2 * BOOT_PREFIX_SIZE or size % SECTOR_SIZE:
        raise RuntimeError("invalid size for disposable GPT image")
    disk_blocks = size // SECTOR_SIZE
    bounds = []
    with image.open("rb") as stream:
        prefix = stream.read(BOOT_PREFIX_SIZE)
        if len(prefix) != BOOT_PREFIX_SIZE:
            raise RuntimeError("short boot prefix")
        for lba, other in ((1, disk_blocks - 1), (disk_blocks - 1, 1)):
            stream.seek(lba * SECTOR_SIZE)
            raw = stream.read(SECTOR_SIZE)
            if (len(raw) != SECTOR_SIZE or raw[:8] != b"EFI PART"
                    or struct.unpack_from("<QQ", raw, 24) != (lba, other)):
                raise RuntimeError(f"invalid GPT header identity at LBA {lba}")
            table, entries, entry_size = struct.unpack_from("<QII", raw, 72)
            first_usable, last_usable = struct.unpack_from("<QQ", raw, 40)
            sectors = (entries * entry_size + SECTOR_SIZE - 1) // SECTOR_SIZE
            if (not 1 <= entries <= 4096 or not 128 <= entry_size <= 4096
                    or not 1 < first_usable <= last_usable < disk_blocks - 1
                    or not (1 < table < table + sectors <= first_usable if lba == 1 else
                            last_usable < table < table + sectors <= lba)):
                raise RuntimeError(f"unbounded GPT entry array at LBA {table}")
            bounds.extend(((lba, 1), (table, sectors)))
    return prefix, tuple((bounds, digest(image, bounds)) for bounds in bounds)


def unchanged_boot_metadata(image, before):
    prefix, gpt = boot_metadata(image)
    old_prefix, old_gpt = before
    if prefix != old_prefix:
        changed = [lba for lba in range(BOOT_PREFIX_SIZE // SECTOR_SIZE)
                   if prefix[lba * SECTOR_SIZE:(lba + 1) * SECTOR_SIZE] !=
                   old_prefix[lba * SECTOR_SIZE:(lba + 1) * SECTOR_SIZE]]
        raise RuntimeError(f"verify-only altered leading image bytes at LBAs {changed}")
    if gpt != old_gpt:
        raise RuntimeError("verify-only changed a GPT header or partition entry array")

def boot(logdir, image, mode, accel, lane, *, fault=None, fsck=None, protected_partitions=()):
    logdir.mkdir()
    regular_image(image)
    firmware, bus = lane.split("-")
    if mode == "seed":
        expected = [OLD, MARK + "two sentinel files fsynced"]
    elif mode == "apply":
        expected = [NEW, MARK + "control rename succeeded"]
    elif mode == "fault":
        expected = [MARK + "rename EIO; second mutation blocked with EIO"]
    elif mode == "old":
        expected = [OLD]
    elif mode == "new":
        expected = [NEW]
    elif mode == "repair":
        expected = [NEW, MARK + "explicit fsync repaired publication"]
    else:
        raise ValueError(f"unknown recovery scene {mode}")
    command = f"exec /app/{GUEST} {mode}"
    exit_marker = f"[EXEC] /app/{GUEST} returned code="
    commands = {command: exit_marker}
    required = ["[TERM-007] Starting main loop", f"[BOOT] firmware={firmware.upper()}",
                "[BOOT] initrd payload OK", "[BOOT] installer payload unavailable", INSTALLED,
                exit_marker + "0", *expected]
    if fsck is not None:
        fsck_exit = "[EXEC] /app/fsck_dunit returned code="
        commands["exec /app/fsck_dunit"] = fsck_exit
        required.extend(["[fsck.dunit] nodes: 4/4 ok", f"[fsck.dunit] verdict={fsck}",
                         fsck_exit + ("0" if fsck == "clean" else "1")])
    forbidden = ["[PANIC]", "[USER-FAULT]", RECOVERY, "[DUNITFS] auto-mounted",
                 "[BOOT] installer payload OK", MARK + "FAIL"]
    markers = logdir / "markers.json"
    markers.write_text(json.dumps({
        "description": f"M5 DunitFS v3 publication: {lane} {mode}",
        "run": {"cmd": list(commands), "command_actions": {
            name: [{"wait_marker": marker, "timeout": 45}] for name, marker in commands.items()
        }},
        "required": required, "forbidden": forbidden,
    }, indent=2) + "\n", encoding="utf-8")
    stats = logdir / "block-stats.json"
    verify_only = mode in ("old", "new")
    boot_before = boot_metadata(image) if verify_only else None
    run(sys.executable, "tools/qemu_test.py", "--disk", str(image), "--disk-bus", bus,
        "--accel", accel, "--cpus", "4", "--qmp-transport", "stdio", "--markers-file", str(markers),
        "--workdir", str(logdir), "--boot-timeout", "180", "--timeout", "280", "--cmd-timeout", "55",
        "--settle", "2", "--post-boot-delay", "3",
        *(["--uefi"] if firmware == "uefi" else []),
        *(["--disk-write-error-sector", str(fault)] if fault is not None else []),
        *(["--block-stats-file", str(stats)] if fault is not None or verify_only else []))
    if fault is not None:
        key = "failed_wr_operations"
        samples = drive_samples(stats, "node-name", "dunit-fault", (key,))
        counts = [sample[key] for sample in samples]
        if counts != [0, 1]:
            raise RuntimeError(f"expected exactly one block write failure during rename: {counts}")
    if verify_only:
        written = readback_prefix_write(stats, lane, protected_partitions)
        unchanged_boot_metadata(image, boot_before)
        if written:
            print(f"{MARK}{lane} {mode}: one pre-command {written}-byte boot-prefix write; "
                  "prefix and GPT unchanged; no command-phase writes/discards", flush=True)
        else:
            print(f"{MARK}{lane} {mode}: zero QMP boot-image writes/discards", flush=True)

def unchanged(image, system, data, system_before, data_before):
    if digest(image, system) != system_before or digest(image, data) != data_before:
        raise RuntimeError("read-only manifest/FS check changed System or Data bytes")


def newer(header, old):
    return (header.same_geometry(old) and header.generation == old.generation + 1
            and header.active == 1 - old.active)


def clone_regular(seed, image):
    regular_image(seed)
    with image.open("xb"):
        pass
    shutil.copyfile(seed, image)
    regular_image(image)


def test_stage(lane_dir, seed, folder, system, data, system_hash, old, accel, lane, stage):
    stages = lane_dir / stage
    stages.mkdir()
    image = folder / "fault.img"
    slot_start, slots = old.bounds(data, 1 - old.active)
    sector = {"inactive-slot": slot_start + slots // 2, "first-header": data[0],
              "mirror-header": data[0] + 1}[stage]
    if not data[0] <= sector < data[0] + data[1]:
        raise RuntimeError("calculated write fault escapes the selected Data partition")
    (stages / "fault.json").write_text(json.dumps({"stage": stage, "absolute_lba": sector,
        "before_generation": old.generation, "before_slot": old.active}, indent=2) + "\n",
        encoding="utf-8")
    clone_regular(seed, image)
    old_slot = digest(image, old.bounds(data))
    boot(stages / "fault", image, "fault", accel, lane, fault=sector)
    first, mirror = headers(image, data)
    if digest(image, system) != system_hash or digest(image, old.bounds(data)) != old_slot:
        raise RuntimeError("fault changed read-only System or previously published slot")
    want_new = stage == "mirror-header"
    if mirror != old or not (newer(first, old) if want_new else first == old):
        raise RuntimeError(f"unexpected superblocks after {stage} pre-write EIO")
    assert_slot_crc(image, data, first)
    if want_new and digest(image, first.bounds(data)) == old_slot:
        raise RuntimeError("new tree did not change metadata slot bytes")
    after_fault = digest(image, data)
    boot(stages / "reopen", image, "new" if want_new else "old", accel, lane,
         fsck="degraded" if want_new else "clean", protected_partitions=(system, data))
    unchanged(image, system, data, system_hash, after_fault)
    if want_new:
        boot(stages / "repair", image, "repair", accel, lane, fsck="clean")
        if headers(image, data) != (first, first) or digest(image, system) != system_hash:
            raise RuntimeError("explicit fsync should mirror the same new generation and preserve System")
        after_repair = digest(image, data)
        boot(stages / "reopen-repaired", image, "new", accel, lane, fsck="clean",
             protected_partitions=(system, data))
        unchanged(image, system, data, system_hash, after_repair)
    print(f"{MARK}{lane} {stage}: exactly one EIO; {'new, repaired' if want_new else 'old, clean'}", flush=True)


def run_lane(logdir, app, accel, lane, stages):
    logdir.mkdir()
    with tempfile.TemporaryDirectory(prefix="image-", dir=logdir) as temporary:
        private = Path(temporary)
        seed, system, data = create_image(private, app)
        system_hash = digest(seed, system)
        boot(logdir / "seed", seed, "seed", accel, lane, fsck="clean")
        primary, backup = headers(seed, data)
        if primary != backup or digest(seed, system) != system_hash:
            raise RuntimeError("expected a clean seed with mirrored v3 headers and stable System")
        assert_slot_crc(seed, data, primary)
        with tempfile.TemporaryDirectory(prefix="control-", dir=private) as temp:
            image = Path(temp) / "control.img"
            clone_regular(seed, image)
            boot(logdir / "control", image, "apply", accel, lane, fsck="clean")
            a, b = headers(image, data)
            if a != b or not newer(a, primary) or digest(image, system) != system_hash:
                raise RuntimeError("fault-free rename did not publish the expected checkpoint")
            assert_slot_crc(image, data, a)
            final_data = digest(image, data)
            boot(logdir / "control-reopen", image, "new", accel, lane, fsck="clean",
                 protected_partitions=(system, data))
            unchanged(image, system, data, system_hash, final_data)
        for stage in stages:
            with tempfile.TemporaryDirectory(prefix=f"{stage}-", dir=private) as temp:
                test_stage(logdir, seed, Path(temp), system, data, system_hash, primary, accel, lane, stage)
    print(f"{MARK}{lane}: exact old/new manifests, fsck, and unchanged System passed", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--workdir", type=Path, default=ROOT / "build/dunitfs-recovery")
    parser.add_argument("--accel", choices=("tcg", "kvm"), default="tcg")
    parser.add_argument("--lane", choices=LANES, action="append", help="repeat to select lanes (default: both)")
    parser.add_argument("--stage", choices=STAGES, action="append", help="repeat to select fault points (default: all)")
    parser.add_argument("--compile-only", action="store_true", help="check the native ELF without image or VM")
    args = parser.parse_args()
    if any(len(arguments) != len(set(arguments)) for arguments in (args.lane or [], args.stage or [])):
        parser.error("do not repeat a lane or stage")
    workdir = args.workdir.resolve()
    if workdir.is_relative_to("/dev"):
        parser.error("--workdir must not refer to a host device directory")
    workdir.mkdir(parents=True, exist_ok=True)
    logs = Path(tempfile.mkdtemp(prefix="run-", dir=workdir))
    print(f"{MARK}logs={logs}", flush=True)
    app = compile_guest(logs)
    if not args.compile_only:
        for lane in args.lane or LANES:
            run_lane(logs / lane, app, args.accel, lane, args.stage or STAGES)


if __name__ == "__main__":
    main()
