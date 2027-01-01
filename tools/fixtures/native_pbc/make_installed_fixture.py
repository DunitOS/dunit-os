#!/usr/bin/env python3
"""Private installed PBC x86_64 AHCI fixture using actual GPT writer + installer helpers."""
import argparse
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import sys

TOOLS = Path(__file__).resolve().parents[2]
ROOT = TOOLS.parent
sys.path.insert(0, str(TOOLS))
from check_image_profile import read_archive
from check_userspace_elf import check
from pack_initrd import pack
from install_disk import (archive_entries, capture_gpt, copy_boot_files, format_dunitfs,
                          format_esp, validate_installed_ranges, _verify_packaged_esp, run)
from test_installed_disk_root import digest
from test_dunitfs_recovery import headers, assert_slot_crc, regular_image

TOTAL = 192 * 2048
RANGES = {1: (2048, 144 * 2048), 2: (145 * 2048, 32 * 2048),
          3: (177 * 2048, TOTAL - 33 - 177 * 2048)}
READY = "[TERM-007] Starting main loop"
INSTALLED = "[DUNIT-ROOT] installed system=read-only data=/persist tmp=volatile"
AHCI = "[AHCI] SATA disk port="
FORBIDDEN = ["[PANIC]", "[PBC] PANIC", "[USER-FAULT]", "[PROCESS-RUN] VFS handles leaked",
             "[DUNIT-ROOT] recovery persist=volatile reason="]


def sha(data):
    return hashlib.sha256(data).hexdigest()


def markers(output, cases, description):
    commands, actions, required = [], {}, [READY, INSTALLED, AHCI, "[PROCESS-RUN] VFS handles clean"]
    for cmd, evidence in cases:
        assert cmd not in actions
        commands.append(cmd)
        actions[cmd] = [{"wait_marker": marker, "timeout": 40} for marker in evidence]
        required.extend(evidence)
    value = {"description": description,
             "run": {"config": "limine_minimal.conf", "cmd": commands, "command_actions": actions},
             "required": sorted(set(required)), "forbidden": FORBIDDEN}
    output.write_text(json.dumps(value, indent=2) + "\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--gpt-writer", type=Path, required=True)
    parser.add_argument("--kernel", type=Path, required=True)
    parser.add_argument("--stage-archive", type=Path, required=True)
    parser.add_argument("--limine-dir", type=Path, required=True)
    parser.add_argument("--out-dir", type=Path, required=True)
    args = parser.parse_args()
    out = args.out_dir.resolve()
    if args.out_dir.is_symlink() or out.exists() or out.is_relative_to("/dev"):
        raise ValueError("use a fresh private regular fixture directory")
    out.mkdir(parents=True)
    payload = out / "payload"
    for folder in ("build", "limine", "manifests"):
        (payload / folder).mkdir(parents=True)
    for name in ("limine", "limine-bios.sys", "BOOTX64.EFI"):
        shutil.copy2(args.limine_dir / name, payload / "limine" / name)
    shutil.copy2(ROOT / "manifests/installed-modules.txt", payload / "manifests/installed-modules.txt")
    shutil.copy2(args.kernel, payload / "build/kernel.elf")

    raw_archive = read_archive(args.stage_archive.read_bytes())
    # Exact current Minimal-derived local applications, not a generic host root.
    ordinary = ("/app/calc", "/app/dsh", "/app/dufetch", "/app/fsck_dunit", "/app/pbc",
                "/assets/exec-path", "/system/share/dunit-image.json")
    entries = {path: raw_archive[path] for path in ordinary}
    check(entries["/app/pbc"], architecture="x86_64")
    check(entries["/app/fsck_dunit"], architecture="x86_64")
    raw = raw_archive["/pbc-test/review.json"]
    manifest = json.loads(raw)
    pin = sha(raw)
    leaves = {}
    for package in manifest["packages"]:
        for file in package["files"]:
            relative = package["name"] + "/" + file["path"]
            data = raw_archive["/pbc-test/good/" + relative]
            if len(data) != file["size"] or sha(data) != file["sha256"]:
                raise ValueError("stage fixture does not match external review")
            leaves[relative] = data
    # Ordinary installed archive accepts only /app, /assets, /system.
    entries["/assets/pbc-test/review.json"] = raw
    for relative, data in leaves.items():
        entries["/assets/pbc-test/good/" + relative] = data
    archive = payload / "build/initrd.img"
    archive.write_bytes(pack(sorted(entries.items())))
    entries = archive_entries(archive)

    disk = out / "installed.img"
    subprocess.run([str(args.gpt_writer.resolve()), str(disk)], check=True)
    regular_image(disk)
    if disk.stat().st_size != TOTAL * 512:
        raise ValueError("unexpected GPT fixture size")
    validate_installed_ranges(disk, RANGES, 3)
    gpt = capture_gpt(disk, RANGES)
    esp = format_esp(disk, *RANGES[1], verify_regular_esp=True)
    copy_boot_files(payload, esp, ROOT / "limine_minimal.conf", "minimal", True)
    format_dunitfs(disk, *RANGES[2], entries, version=2)
    # A previous separate candidate is seeded and must survive the new copy.
    old = {"/pbc-stage-prior/review.json": raw}
    old.update({"/pbc-stage-prior/packages/" + relative: data for relative, data in leaves.items()})
    format_dunitfs(disk, *RANGES[3], old, directories=(), version=3)
    if capture_gpt(disk, RANGES).protected != gpt.protected:
        raise ValueError("formatter altered protected GPT")
    run([str(payload / "limine/limine"), "bios-install", str(disk)])
    if capture_gpt(disk, RANGES).identity != gpt.identity:
        raise ValueError("BIOS installer altered GPT partition identity")
    _verify_packaged_esp(disk, *RANGES[1], esp, payload)
    first, mirror = headers(disk, RANGES[3])
    if first != mirror or first.generation != 1:
        raise ValueError("unexpected seed Data checkpoints")
    assert_slot_crc(disk, RANGES[3], first)
    baseline = {"ranges": RANGES, "generation": first.generation,
                "system_sha256": digest(disk, RANGES[2]).hex(), "esp_sha256": digest(disk, RANGES[1]).hex(),
                "data_sha256": digest(disk, RANGES[3]).hex(),
                "kernel_sha256": sha(args.kernel.read_bytes()), "pbc_sha256": sha(entries["/app/pbc"]),
                "archive_sha256": sha(archive.read_bytes()), "manifest_sha256": pin}
    (out / "baseline.json").write_text(json.dumps(baseline, indent=2) + "\n")
    files, size = len(leaves), sum(map(len, leaves.values()))
    verified = [f"[PBC] pinned stage bytes verified: {files} files, {size} bytes; no install or ABI/mode claim",
                "[EXEC] /app/pbc returned code=0"]
    copied = [f"[PBC] fresh candidate synced and read back: {files} files, {size} bytes; no activation or persistence claim",
              "[EXEC] /app/pbc returned code=0"]
    clean = ["[fsck.dunit] verdict=clean", "[fsck.dunit] superblocks: primary=yes backup=yes slot_crc=yes",
             "[fsck.dunit] issues: 0 corrupt, 0 duplicate path(s), 0 extent error(s), 0 bitmap error(s)",
             "[EXEC] /app/fsck_dunit returned code=0"]
    source_review = "/assets/pbc-test/review.json"
    old_root, new_root = "/persist/pbc-stage-prior", "/persist/pbc-stage-new"
    precheck = (f"exec /app/pbc --verify-stage {old_root}/packages {source_review} {pin}", verified)
    stage = (f"exec /app/pbc --stage /assets/pbc-test/good {source_review} {pin} {new_root}", copied)
    reread = (f"exec /app/pbc --verify-stage {new_root}/packages {new_root}/review.json {pin}", verified)
    original = (f"exec /app/pbc --verify-stage {old_root}/packages {old_root}/review.json {pin}", verified)
    fsck = ("exec /app/fsck_dunit", clean)
    markers(out / "stage-markers.json", [precheck, stage, reread, original, fsck],
            "Installed V3 Data native fresh candidate, prior candidate preserved")
    markers(out / "reopen-markers.json", [reread, original, fsck],
            "Same installed disk, native manifest/bytes readback after orderly emulator stop")
    power = {"description": "Optional standalone installed guest poweroff",
             "run": {"cmd": ["poweroff"], "guest_shutdown": "guest-shutdown"},
             "required": [READY, INSTALLED, AHCI, "[POWER] poweroff requested"],
             "forbidden": FORBIDDEN + ["[POWER] poweroff FAILED"]}
    (out / "poweroff-markers.json").write_text(json.dumps(power, indent=2) + "\n")
    print(disk)


if __name__ == "__main__":
    main()
