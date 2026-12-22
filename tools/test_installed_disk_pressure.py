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
PATHS = (
    "/persist/disk-pressure/musl_disk_pressure_worker",
    "/persist/disk-pressure/libdunit_disk_pressure.so",
)
# The two half-filled payloads in disk_pressure_fixture.h, not the ELF file hashes.
PAYLOAD_HASHES = ("c56d7f430fc22325", "d64130b5f1f22325")
HEADROOM = 64 * 1024 * 1024
PRESSURE_MIN = 32 * 1024 * 1024
PRESSURE_MAX = 384 * 1024 * 1024
DECIMAL = r"([0-9]{1,20})"
DIGEST = r"([0-9a-f]{16})"
LINE = re.compile(r"^(?:(?:\[STDOUT\]|\[STDERR\]) )?\[DISK-PRESSURE\] (.*)$")
FINGERPRINT = re.compile(rf"(saved|verified) (\S+) bytes={DECIMAL} fnv1a64={DIGEST}")
RSS = re.compile(rf"\[USER-RSS\] pid={DECIMAL} owned={DECIMAL} borrowed={DECIMAL}"
                 rf" inaccessible={DECIMAL} page_tables={DECIMAL}(?: pmm_free_bytes={DECIMAL})?")
OVERLAP = re.compile(rf"(verify|pressure) overlap first_pid={DECIMAL} second_pid={DECIMAL}"
                     rf" elf={DIGEST} dso={DIGEST} ready_ns={DECIMAL}")
PMM = re.compile(rf"(verify|pressure) dso pmm_free_before={DECIMAL} first={DECIMAL} both={DECIMAL}")
REAP = re.compile(rf"(verify|pressure) reaped pmm_free_bytes={DECIMAL}")
RESIDENT = re.compile(rf"anonymous_bytes={DECIMAL} free_before={DECIMAL} free_loaded={DECIMAL}")
RELEASED = re.compile(rf"anonymous pressure reclaimed free_before_unmap={DECIMAL} free_after_unmap={DECIMAL}")


def number(text: str) -> int:
    value = int(text)
    if value >= 1 << 64:
        raise ValueError("disk pressure numeric field exceeds u64")
    return value


def records(lines: list[str]) -> list[tuple[int, str]]:
    found = []
    for index, line in enumerate(lines):
        match = LINE.fullmatch(line)
        if match and (not found or match[1] != found[-1][1]):
            # Terminal mirroring may immediately echo an identical record.
            found.append((index, match[1]))
    return found


def collect_fingerprints(rows: list[tuple[int, str]], verb: str) -> dict:
    found = {}
    for (_, row), expected_path in zip(rows, PATHS, strict=True):
        match = FINGERPRINT.fullmatch(row)
        if not match or match[1] != verb or match[2] != expected_path:
            raise ValueError(f"unexpected {verb} payload path or record: {row}")
        size = number(match[3])
        if size < PAYLOAD_BYTES:
            raise ValueError(f"not a multi-MiB {verb} payload: {expected_path}")
        found[expected_path] = {"bytes": size, "fnv1a64": match[4]}
    return found


def fingerprints(serial: str, verb: str) -> dict:
    rows = records(serial.splitlines())
    if len(rows) != len(PATHS):
        raise ValueError(f"missing, additional, or conflicting {verb} payload records")
    return collect_fingerprints(rows, verb)


def measurements(serial: str, mode: str, saved: dict) -> dict:
    if mode not in ("verify", "pressure"):
        raise ValueError(f"unknown disk pressure mode: {mode}")
    lines = serial.splitlines()
    rows = records(lines)
    under_pressure = mode == "pressure"
    if len(rows) != (7 if under_pressure else 5):
        raise ValueError(f"missing, additional, or conflicting {mode} pressure records")
    if collect_fingerprints(rows[:2], "verified") != saved:
        raise ValueError(f"{mode} disk fingerprints differ from seed")
    start = 3 if under_pressure else 2
    overlap_index, overlap_row = rows[start]
    overlap = OVERLAP.fullmatch(overlap_row)
    pmm = PMM.fullmatch(rows[start + 1][1])
    reclaim = REAP.fullmatch(rows[start + 2][1])
    if any(not match or match[1] != mode for match in (overlap, pmm, reclaim)):
        raise ValueError(f"missing or out-of-order {mode} timing, PMM or reap measurement")
    workers = [number(overlap[2]), number(overlap[3])]
    ready = number(overlap[6])
    if tuple(overlap.group(4, 5)) != PAYLOAD_HASHES or not ready:
        raise ValueError(f"{mode} payload checksum or ready timing mismatch")
    if len(set(workers)) != len(workers) or any(not 0 < pid < 1 << 31 for pid in workers):
        raise ValueError(f"{mode} lacks two distinct live worker PIDs")
    samples = {}
    for line in lines[:overlap_index]:
        sample = RSS.fullmatch(line)
        if not sample or (pid := number(sample[1])) not in workers:
            continue
        if pid in samples:
            raise ValueError(f"{mode} has duplicate RSS samples for worker {pid}")
        samples[pid] = tuple(map(number, sample.group(2, 3, 4, 5)))
    if set(samples) != set(workers):
        raise ValueError(f"{mode} lacks RSS samples for both children before the overlap witness")
    resident = []
    for pid in workers:
        owned, borrowed, inaccessible, tables = samples[pid]
        if min(owned, borrowed) * PAGE_BYTES < PAYLOAD_BYTES:
            raise ValueError(f"{mode} worker {pid} lacks full eager PIE or file-backed DSO residency")
        resident.append({"pid": pid, "owned_pages": owned, "borrowed_pages": borrowed,
                         "inaccessible_pages": inaccessible, "page_table_pages": tables,
                         "rss_bytes_at_barrier": (owned + borrowed) * PAGE_BYTES})
    before, first, both = map(number, pmm.group(2, 3, 4))
    reaped = number(reclaim[2])
    if before < first + PAYLOAD_BYTES or first >= both + PAYLOAD_BYTES // 2:
        raise ValueError(f"{mode} PMM snapshots do not witness the C DSO sharing contract")
    if reaped < both + 2 * PAYLOAD_BYTES:
        raise ValueError(f"{mode} worker memory was not reclaimed")
    result = {"workers": resident, "pair_ready_ns": ready,
              "elf_payload_fnv1a64": overlap[4], "dso_payload_fnv1a64": overlap[5],
              "pmm_free_bytes_before_dso": before, "pmm_free_bytes_first_dso": first,
              "pmm_free_bytes_both_dso": both, "pmm_free_bytes_after_reap": reaped}
    if under_pressure:
        pressure = RESIDENT.fullmatch(rows[2][1])
        released = RELEASED.fullmatch(rows[-1][1])
        if not pressure or not released:
            raise ValueError("missing or out-of-order anonymous pressure and release measurements")
        size, initial, loaded = map(number, pressure.groups())
        before_unmap, after_unmap = map(number, released.groups())
        expected = min(initial - HEADROOM, PRESSURE_MAX) // PAGE_BYTES * PAGE_BYTES
        if size < PRESSURE_MIN or size != expected or initial < loaded + size:
            raise ValueError("anonymous pressure size or residency disagrees with the C workload")
        if after_unmap < before_unmap + size:
            raise ValueError("anonymous pressure mapping was not fully reclaimed")
        result.update(anonymous_bytes=size, pmm_free_before_pressure=initial,
                      pmm_free_under_pressure=loaded, pmm_free_before_unmap=before_unmap,
                      pmm_free_after_unmap=after_unmap)
    return result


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
        (run / "measurements.json").write_text(json.dumps(result, indent=2) + "\n")
        return 0
    finally:
        disk.unlink(missing_ok=True)


if __name__ == "__main__":
    raise SystemExit(main())
