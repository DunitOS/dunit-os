#!/usr/bin/env python3
"""Run the installed multi-MiB ELF and DSO pair with and without memory pressure."""

import argparse
import json
from pathlib import Path
import re
import tempfile

from test_installed_disk_ldso import ROOT, run_phase


PAGE_BYTES = 4096
PAYLOAD_BYTES = 2 * 1024 * 1024
FINGERPRINT = re.compile(
    r"\[DISK-PRESSURE\] (saved|verified) (/persist/disk-pressure/\S+) bytes=(\d+) fnv1a64=([0-9a-f]{16})"
)
RSS = re.compile(r"\[USER-RSS\] pid=(\d+) owned=(\d+) borrowed=(\d+) inaccessible=(\d+) page_tables=(\d+)")


def fingerprints(serial: str, verb: str) -> dict:
    found = {path: {"bytes": int(size), "fnv1a64": digest}
             for action, path, size, digest in FINGERPRINT.findall(serial) if action == verb}
    if len(found) != 2 or any(record["bytes"] < PAYLOAD_BYTES for record in found.values()):
        raise ValueError(f"missing multi-MiB {verb} payload records")
    return found


def measurements(serial: str, mode: str, saved: dict) -> dict:
    if fingerprints(serial, "verified") != saved:
        raise ValueError(f"{mode} disk fingerprints differ from seed")
    overlap = re.search(
        rf"\[DISK-PRESSURE\] {mode} overlap first_pid=(\d+) second_pid=(\d+) elf=([0-9a-f]{{16}})"
        rf" dso=([0-9a-f]{{16}}) ready_ns=(\d+)", serial,
    )
    pmm = re.search(rf"\[DISK-PRESSURE\] {mode} dso pmm_free_before=(\d+) first=(\d+) both=(\d+)", serial)
    reclaim = re.search(rf"\[DISK-PRESSURE\] {mode} reaped pmm_free_bytes=(\d+)", serial)
    if not overlap or not pmm or not reclaim:
        raise ValueError(f"missing {mode} timing, PMM or reap measurement")
    workers = [int(overlap[1]), int(overlap[2])]
    samples = {int(pid): (int(owned), int(borrowed), int(inaccessible), int(tables))
               for pid, owned, borrowed, inaccessible, tables in RSS.findall(serial)}
    if len(set(workers)) != len(workers) or any(pid not in samples for pid in workers):
        raise ValueError(f"{mode} lacks independent RSS samples for both children")
    resident = []
    for pid in workers:
        owned, borrowed, inaccessible, tables = samples[pid]
        if min(owned, borrowed) * PAGE_BYTES < PAYLOAD_BYTES:
            raise ValueError(f"{mode} worker {pid} lacks full eager PIE or file-backed DSO residency")
        resident.append({"pid": pid, "owned_pages": owned, "borrowed_pages": borrowed,
                         "inaccessible_pages": inaccessible, "page_table_pages": tables,
                         "rss_bytes_at_barrier": (owned + borrowed) * PAGE_BYTES})
    before, first, both = map(int, pmm.groups())
    return {"workers": resident, "pair_ready_ns": int(overlap[5]),
            "elf_payload_fnv1a64": overlap[3], "dso_payload_fnv1a64": overlap[4],
            "pmm_free_bytes_before_dso": before, "pmm_free_bytes_first_dso": first,
            "pmm_free_bytes_both_dso": both, "pmm_free_bytes_after_reap": int(reclaim[1])}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--workdir", type=Path, default=ROOT / "build/installed-disk-pressure")
    args = parser.parse_args()
    workdir = args.workdir.resolve()
    workdir.mkdir(parents=True, exist_ok=True)
    run = Path(tempfile.mkdtemp(prefix="run-", dir=workdir))
    disk = run / "seed/dunit-test-disk.img"
    print(f"[DISK-PRESSURE] logs in {run}", flush=True)
    try:
        case = "m6_disk_pressure_seed_markers.json"
        if status := run_phase(run / "seed", case, ["--build-disk"], "BIOS"):
            return status
        seed = fingerprints((run / "seed/qemu-serial.full.log").read_text(), "saved")
        result = {"boot_archive_bytes": (ROOT / "build/initrd.img").stat().st_size,
                  "files": seed, "modes": {}}
        for mode, contract in (("verify", "m6_disk_pressure_verify_markers.json"),
                               ("pressure", "m6_disk_pressure_markers.json")):
            if status := run_phase(run / mode, contract, ["--disk", str(disk), "--uefi"], "UEFI"):
                return status
            serial = (run / mode / "qemu-serial.full.log").read_text()
            result["modes"][mode] = measurements(serial, mode, seed)
            if mode == "pressure":
                pressure = re.search(r"\[DISK-PRESSURE\] anonymous_bytes=(\d+) free_before=(\d+) free_loaded=(\d+)", serial)
                released = re.search(r"\[DISK-PRESSURE\] anonymous pressure reclaimed free_before_unmap=(\d+)"
                                     r" free_after_unmap=(\d+)", serial)
                if not pressure or not released:
                    raise ValueError("missing anonymous pressure residency or reclamation measurements")
                size, before, loaded = map(int, pressure.groups())
                before_unmap, after_unmap = map(int, released.groups())
                if after_unmap - before_unmap < size:
                    raise ValueError("anonymous pressure mapping was not fully reclaimed")
                result["modes"][mode].update(anonymous_bytes=size, pmm_free_before_pressure=before,
                                             pmm_free_under_pressure=loaded,
                                             pmm_free_before_unmap=before_unmap,
                                             pmm_free_after_unmap=after_unmap)
        (run / "measurements.json").write_text(json.dumps(result, indent=2) + "\n")
        return 0
    finally:
        disk.unlink(missing_ok=True)


if __name__ == "__main__":
    raise SystemExit(main())
