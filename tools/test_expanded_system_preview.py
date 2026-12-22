#!/usr/bin/env python3
"""Qualify the expanded System v3 Terminal/rescue geometry in a disposable TCG guest.

Run against an already prepared ordinary Minimal build including installed init.
This driver creates only its own new regular image, never an installer/data
migration and never a physical target.
"""

from __future__ import annotations

import argparse
import hashlib
import json
from pathlib import Path
import struct
import tempfile

from install_disk import (
    GPT_BACKUP_SECTORS, MIB, SECTOR_SIZE, _dunitfs_geometry, format_dunitfs,
    validate_installed_ranges,
)
from installed_system import load_installed_system
from test_installed_disk_root import digest
from test_installed_session import (
    ROOT, V3_ASSETS, V3_WITNESS, V3_WITNESS_PATH, boot, install_new,
    named_regular, require_rescue_inventory, require_system_version,
    select_actual_rescue_entry, unchanged,
)

EXACT_FLAGS = ("--disk-root", "--installed-system-v1", "--expanded-system-v1",
               "--image-size-mib", "384", "--system-fs-version", "3")
EXPECTED_PARTS = {1: (2_048, 294_912), 2: (296_960, 327_680), 3: (624_640, 161_759)}
BIOSTCG = "bios-ahci"
UEFITCG = "uefi-ahci"
UEFI_VIRTIO_TCG = "uefi-virtio"
BOOT_LANES = (BIOSTCG, UEFITCG, UEFI_VIRTIO_TCG)


def fixture_witness(files):
    augmented = dict(files)
    # This file precedes the small witness in the formatter's canonical order,
    # causing its data to land beyond the former 32 MiB System boundary.
    pad = f"{V3_ASSETS}/asset-000-padding.bin"
    if {pad, V3_WITNESS_PATH} & augmented.keys():
        raise RuntimeError("expanded System witness would overwrite a production file")
    augmented[pad] = bytes(33 * MIB)
    augmented[V3_WITNESS_PATH] = (V3_WITNESS + "\n").encode()
    return augmented


def require_late_witness(image, part):
    named_regular(image)
    geom = _dunitfs_geometry(part[1], 3)
    table_at = part[0] + geom["slot0_start"] + geom["bitmap_blocks"]
    with image.open("rb") as stream:
        stream.seek(table_at * SECTOR_SIZE)
        for _ in range(geom["max_nodes"]):
            node = stream.read(256)
            if len(node) != 256:
                raise RuntimeError("short expanded System node table")
            path_len, = struct.unpack_from("<H", node, 128)
            if node[0] and node[132:132 + path_len] == V3_WITNESS_PATH[1:].encode():
                size, = struct.unpack_from("<Q", node, 8)
                first, blocks = struct.unpack_from("<QQ", node, 32)
                if (node[1] != 1 or node[4] != 1 or not 1 <= size <= SECTOR_SIZE or blocks != 1
                        or first < 32 * MIB // SECTOR_SIZE or first + blocks > part[1]):
                    raise RuntimeError("expanded witness is not beyond the former System end")
                stream.seek((part[0] + first) * SECTOR_SIZE)
                if stream.read(size) != (V3_WITNESS + "\n").encode():
                    raise RuntimeError("expanded System witness bytes differ before boot")
                return part[0] + first
    raise RuntimeError("expanded System witness is absent")


def gpt_digest(image):
    named_regular(image)
    size = GPT_BACKUP_SECTORS * SECTOR_SIZE
    with image.open("rb") as stream:
        primary = stream.read(size + SECTOR_SIZE)  # includes the protective MBR
        stream.seek(-size, 2)
        backup = stream.read(size)
        if len(primary) != size + SECTOR_SIZE or len(backup) != size:
            raise RuntimeError("expanded System GPT evidence is truncated")
    return hashlib.sha256(primary + backup).hexdigest()


def verify(folder, lane=BIOSTCG, *, scene_runner=None):
    if lane not in BOOT_LANES:
        raise ValueError(f"unsupported expanded-preview lane: {lane}")
    # Reuse the official strict scene runner; a matched-donor lab wrapper can
    # attach independent read-back and provenance without modifying the guest.
    scene_runner = boot if scene_runner is None else scene_runner
    folder.mkdir()
    with tempfile.TemporaryDirectory(prefix="private-", dir=folder) as temp:
        private = Path(temp)
        image = private / "expanded.img"
        parts = install_new(image, EXACT_FLAGS)
        if parts != EXPECTED_PARTS:
            raise RuntimeError("unexpected expanded-preview partition bounds")
        validate_installed_ranges(image, parts, 2, expanded_system=True)
        require_system_version(image, parts[2], 3)
        require_system_version(image, parts[3], 2)
        session = load_installed_system(ROOT, parts[2][1] * SECTOR_SIZE)
        require_rescue_inventory(image, parts[1], private)
        if (private / "rescue-initrd.img").read_bytes() != session.rescue_archive:
            raise RuntimeError("expanded-preview ESP rescue differs from ordinary same-build rescue")
        format_dunitfs(image, *parts[2], fixture_witness(session.system_files), version=3,
                       directories=session.system_directories, executables=session.executables)
        require_system_version(image, parts[2], 3)
        witness_lba = require_late_witness(image, parts[2])

        esp, system, blank_data = (digest(image, parts[index]) for index in (1, 2, 3))
        gpt = gpt_digest(image)
        scene_runner(folder / "terminal", image, "tcg", lane, mode="stock",
                     provisioning="provisioning complete", v3_asset=True)
        installed_data = digest(image, parts[3])
        if installed_data == blank_data or digest(image, parts[1]) != esp or gpt_digest(image) != gpt:
            raise RuntimeError("expected Data-only Terminal provisioning")
        unchanged(image, parts, system, installed_data)

        select_actual_rescue_entry(image, parts[1], private)
        rescue_esp = digest(image, parts[1])  # baseline after deliberate menu selection
        scene_runner(folder / "explicit-recovery", image, "tcg", lane, mode="rescue",
                     reason="explicit-recovery")
        if digest(image, parts[1]) != rescue_esp or gpt_digest(image) != gpt:
            raise RuntimeError("explicit recovery changed its ESP or GPT")
        unchanged(image, parts, system, installed_data)

    (folder / "summary.json").write_text(json.dumps({
        "accel": "tcg", "lane": lane, "image_mib": 384, "ranges": parts,
        "system_fs_version": 3, "data_fs_version": 2, "witness_lba": witness_lba,
        "both_gpt_headers_and_tables_sha256_unchanged": gpt,
        "terminal_esp_sha256_unchanged": esp.hex(), "recovery_esp_sha256_unchanged": rescue_esp.hex(),
        "system_sha256_unchanged": system.hex(), "data_sha256_after_provisioning": installed_data.hex(),
    }, indent=2) + "\n", encoding="utf-8")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--workdir", type=Path, required=True, help="new absolute scratch output")
    parser.add_argument("--lane", choices=BOOT_LANES, default=BIOSTCG,
                        help="firmware and storage bus (UEFI uses fresh OVMF VARS per scene)")
    args = parser.parse_args()
    folder = args.workdir.resolve()
    if not args.workdir.is_absolute() or args.workdir.is_symlink() or folder.exists() or folder.is_relative_to("/dev"):
        parser.error("--workdir must be a new absolute scratch directory, never a device")
    verify(folder, args.lane)


if __name__ == "__main__":
    main()
