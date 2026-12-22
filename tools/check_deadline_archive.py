#!/usr/bin/env python3
"""Recheck the portable OP2 reference archive without launching QEMU."""

import argparse
from itertools import product
import json
from math import ceil
from pathlib import Path
import re

from deadline_bench import (
    APIC_MODES, DELAYS_MS, IDLE_DELAY_MS, WAKE_LIMIT_NS, counters, load_json,
    uint, verify_clock, verify_topology, verify_trials,
)
from test_smp_boot import verify_hardware_rows

LANES = {
    f"{firmware.lower()}-{clock}-{cpus}cpu": (firmware, clock, cpus)
    for firmware, clock, cpus in product(("BIOS", "UEFI"), ("hpet", "pit"), (1, 4))
}
CPU_FIELDS = ("cpu", "apic", "ready", "ipi", "timer", "work")
SCOPE = "archived xAPIC reference; no VM run or artifact attestation"


def audit(archive):
    if not isinstance(archive, dict):
        raise ValueError("expected a portable OP2 reference object")
    if (not counters(archive.get("quiet_and_loaded_delays_ms"), len(DELAYS_MS))
            or archive["quiet_and_loaded_delays_ms"] != DELAYS_MS
            or any(not uint(archive.get(key)) or archive[key] != expected for key, expected in (
                ("idle_delay_ms", IDLE_DELAY_MS), ("quiet_and_loaded_warmup_trials", 1),
                ("wake_overshoot_limit_ns", WAKE_LIMIT_NS)))):
        raise ValueError("archived workload does not match the fixed deadline contract")

    image = archive.get("smoke_image")
    qemu = archive.get("qemu")
    if (not isinstance(image, dict) or image.get("profile") != "full"
            or image.get("config") != "limine_test_terminal.conf"
            or not uint(image.get("iso_bytes")) or not image["iso_bytes"]
            or any(not isinstance(image.get(key), str) or not re.fullmatch(r"[0-9a-f]{64}", image[key])
                   for key in ("iso_sha256", "kernel_sha256", "initrd_sha256"))):
        raise ValueError("missing or invalid archived smoke image metadata")
    if not isinstance(qemu, dict) or qemu.get("machine") != "q35,accel=kvm":
        raise ValueError("unexpected recorded accelerator or machine")

    cases = archive.get("cases")
    if not isinstance(cases, dict) or cases.keys() != LANES.keys():
        raise ValueError("archive must contain exactly the eight OP2 reference lanes")
    checked = {}
    for name, (firmware, clock, cpus) in LANES.items():
        try:
            case = cases[name]
            if (not isinstance(case, dict) or case.get("firmware") != firmware
                    or case.get("apic_mode") != APIC_MODES["xapic"]):
                raise ValueError("unexpected firmware or APIC mode")
            verify_topology(case.get("topology"), cpus)
            verify_clock(case.get("clock"), clock)
            cpu_rows = case.get("boot_cpu_rows")
            if not isinstance(cpu_rows, list) or not all(isinstance(row, dict) for row in cpu_rows):
                raise ValueError("invalid boot CPU rows")
            verify_hardware_rows([tuple(row.get(field) for field in CPU_FIELDS) for row in cpu_rows], cpus)
            trials = case.get("trials")
            verify_trials(trials, cpus)
            waits = sum(len(row["overshoot_ns"]) for row in trials)
            if any(not uint(case.get(key)) or case[key] != value for key, value in (
                    ("waits_delivered", waits), ("early_wakes", 0), ("missed_wakes", 0))):
                raise ValueError("archived wake totals disagree with the trial records")
        except ValueError as exc:
            raise ValueError(f"{name}: {exc}") from exc
        checked[name] = {"waits_delivered": waits, "scenes": {}}
        for scene in ("quiet", "loaded"):
            values = sorted(ns for row in trials if row["scene"] == scene and row["trial"] > 0
                            for ns in row["overshoot_ns"])
            checked[name]["scenes"][scene] = {
                "samples": len(values), "p95_ns": values[ceil(.95 * len(values)) - 1], "max_ns": values[-1],
            }
    return {
        "scope": SCOPE, "recorded_machine": qemu["machine"], "recorded_iso_sha256": image["iso_sha256"],
        "waits_delivered": sum(case["waits_delivered"] for case in checked.values()), "lanes": checked,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path, help="portable eight-case OP2 deadline archive")
    args = parser.parse_args()
    try:
        result = audit(load_json(args.archive.read_text(encoding="utf-8")))
    except (OSError, ValueError) as exc:
        parser.exit(1, f"{args.archive}: {exc}\n")
    print(json.dumps(result, indent=2))


if __name__ == "__main__":
    main()
