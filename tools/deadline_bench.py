#!/usr/bin/env python3
"""Check native WaitSet deadlines and count PIT/LAPIC events across QEMU boots."""

import argparse
from itertools import product
import json
from math import ceil
from pathlib import Path
import re
import subprocess
import sys

from dunit_cli import ROOT
from qemu_test import config_with_token
from test_smp_boot import verify_hardware

APP = "/app/waitset_test"
READY = "[TERM-007] Starting main loop"
EXIT = f"[EXEC] {APP} returned code=0"
TRIALS = 6
DELAYS_MS = [13, 17, 23, 29] * 4
NS_PER_MS = 1_000_000
WAKE_LIMIT_NS = 500 * NS_PER_MS
APIC_MODES = {"xapic": "xapic-mmio", "x2apic": "x2apic-msr"}
PIT_MASKED = "[CLOCK-PROBE] PIT IRQ0 masked for BSP LAPIC watchdog"


def manifest(firmware, clock, cpus, apic_mode="xapic", pit_masked=False):
    command = f"exec {APP} deadlines {cpus}"
    required = [
        READY, EXIT, "[DEADLINE] all waits delivered and workers joined",
        f"[BOOT] firmware={firmware}", f"[CLOCK-SMP] bracketed_cpus={cpus}",
        f"[CLOCK] source={clock} resolution_ns=",
        "[CLOCK-PROBE] IRQ-off counter progress >=2000000 ns, PIT delivery unchanged OK"
        if clock == "hpet" else "[CLOCK-PROBE] PIT fallback active",
        f"[SMP] apic_mode={APIC_MODES[apic_mode]}",
    ]
    forbidden = [
        "[PANIC]", "[WAITSET] FAIL", "[PROCESS-RUN] VFS handles leaked",
        {"marker": "[USER-FAULT]", "after": READY},
    ]
    if pit_masked:
        required.append(PIT_MASKED)
    else:
        forbidden.append(PIT_MASKED)
    if cpus > 1:
        required += [
            f"[SMP-DISPATCH] dispatch_cpus={cpus}",
            "[REMOTE-STOP] AP CPL3 IPI stop, root restore and wait publication OK",
        ]
    else:
        forbidden.append("[SMP-DISPATCH]")
    return {
        "run": {
            "config": "limine_test_terminal.conf",
            "cmd": [command],
            "command_actions": {command: [{"wait_marker": EXIT, "timeout": 60}]},
        },
        "required": required,
        "forbidden": forbidden,
    }


def verify(serial, metadata, clock, cpus, apic_mode="xapic", pit_masked=False):
    boot = verify_hardware(serial, cpus)
    modes = re.findall(r"^\[SMP\] apic_mode=(\S+)$", serial, re.M)
    if modes != [APIC_MODES[apic_mode]]:
        raise ValueError(f"unexpected guest APIC mode: {modes}")
    guest = metadata["guest"]
    if any(guest[key] != cpus for key in
           ("emulator_vcpus", "kernel_online_cpus", "dispatch_cpus")):
        raise ValueError("unexpected emulator/online/dispatch CPU count")
    observed = metadata["clock"]
    if (observed["guest_source"] != clock or observed["guest_timer_event"] != "pit-100hz"
            or observed["guest_resolution_ns"] != {"hpet": 10, "pit": 10_000_000}[clock]):
        raise ValueError(f"unexpected guest clock metadata: {observed}")

    records = re.findall(r"^\[STDOUT\] \[DEADLINE\] (\{[^\n]+\})$", serial, re.M)
    rows = [json.loads(line) for line in records]
    order = [("idle", 0)] + list(product(("quiet", "loaded"), range(TRIALS)))
    if [(row["scene"], row["trial"]) for row in rows] != order:
        raise ValueError("missing or out-of-order deadline trials")
    if "[PROCESS-RUN] VFS handles clean" not in serial.split(EXIT, 1)[1]:
        raise ValueError("missing benchmark cleanup")

    for row in rows:
        label = (row["scene"], row["trial"])
        delays = [1003] if row["scene"] == "idle" else DELAYS_MS
        elapsed = row["overshoot_ns"]
        if len(elapsed) != len(delays) or any(not 0 <= ns < WAKE_LIMIT_NS for ns in elapsed):
            raise ValueError(f"incomplete deadline delivery in {label}")
        if row["span_ns"] < sum(delays) * NS_PER_MS + sum(elapsed):
            raise ValueError(f"inconsistent timestamps in {label}")
        if len(row["lapic"]) != cpus:
            raise ValueError(f"invalid LAPIC counter count in {label}")
        if pit_masked:
            if row["pit"] != 0 or row["lapic"][0] <= 0:
                raise ValueError(f"missing BSP LAPIC fallback or unexpected PIT events in {label}")
        elif row["pit"] <= 0 or row["lapic"][0] != 0:
            raise ValueError(f"missing BSP PIT or duplicate BSP LAPIC events in {label}")
        chunks = row["worker_chunks"]
        if len(chunks) != 4 or any((count > 0) != (row["scene"] == "loaded") for count in chunks):
            raise ValueError(f"worker progress mismatch in {label}")

    # Allow one AP tick at the boundary of the blocked idle interval.
    if any(count > 1 for count in rows[0]["lapic"][1:]):
        raise ValueError("periodic LAPIC events persisted while idle")
    loaded = [row for row in rows if row["scene"] == "loaded" and row["trial"] > 0]
    if any(not any(row["lapic"][cpu] > 0 for row in loaded) for cpu in range(1, cpus)):
        raise ValueError("an active AP delivered no LAPIC timer events under load")
    return {
        "apic_mode": modes[0], "pit_irq0_masked": pit_masked,
        "boot_cpu_rows": boot, "trials": rows,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--iso", type=Path, help="reuse a full terminal smoke ISO")
    parser.add_argument("--output", type=Path, default=ROOT / "build/performance/op2-timers")
    parser.add_argument("--apic-mode", choices=APIC_MODES, default="xapic")
    parser.add_argument("--cpus", type=int, nargs="+", default=(1, 4))
    parser.add_argument("--pit-masked", action="store_true",
                        help="mask guest IRQ0 and verify the LAPIC watchdog with HPET")
    args = parser.parse_args()
    if any(not 1 <= cpu <= 4 for cpu in args.cpus):
        parser.error("the deadline fixture supports 1 to 4 vCPUs")
    iso = args.iso.resolve() if args.iso else None
    output = args.output.resolve()
    image_hash = None
    results = {}
    clocks = ("hpet",) if args.pit_masked else ("hpet", "pit")
    for firmware, clock, cpus in product(("BIOS", "UEFI"), clocks, args.cpus):
        case = f"{firmware.lower()}-{clock}-{cpus}cpu-{args.apic_mode}"
        if args.pit_masked:
            case += "-pit-masked"
        folder = output / case
        folder.mkdir(parents=True, exist_ok=True)
        markers = folder / "markers.json"
        suite = manifest(firmware, clock, cpus, args.apic_mode, args.pit_masked)
        if args.pit_masked and iso is None:
            suite["run"]["config"] = config_with_token(
                suite["run"]["config"], folder / "config", "bsp_pit_irq=off"
            )
        markers.write_text(json.dumps(suite, indent=2) + "\n")
        metadata_path = folder / "metadata.json"
        command = [
            sys.executable, str(ROOT / "tools/qemu_test.py"),
            *(["--iso", str(iso)] if iso else ["--build"]),
            "--markers-file", str(markers), "--workdir", str(folder),
            "--performance-record", str(metadata_path), "--qmp-transport", "stdio",
            "--accel", "kvm", "--cpus", str(cpus), "--boot-timeout", "120",
            "--cmd-timeout", "90", "--timeout", "240",
        ]
        if args.apic_mode == "xapic":
            command += ["--qemu-arg=-cpu", "--qemu-arg=host,x2apic=off"]
        if firmware == "UEFI":
            command.append("--uefi")
        if clock == "pit":
            command += ["--qemu-arg=-machine", "--qemu-arg=hpet=off"]
        print(f"[DEADLINE-BENCH] {case} ({folder})", flush=True)
        with (folder / "run.log").open("w") as log:
            subprocess.run(command, cwd=ROOT, stdout=log, stderr=subprocess.STDOUT, check=True)
        if iso is None:
            iso = ROOT / "build/microkernel.iso"
        metadata = json.loads(metadata_path.read_text())
        case_hash = metadata["image"]["sha256"]
        if image_hash is None:
            image_hash = case_hash
        elif case_hash != image_hash:
            raise ValueError("the ISO changed during the deadline matrix")
        serial = (folder / "qemu-serial.full.log").read_text()
        result = verify(serial, metadata, clock, cpus, args.apic_mode, args.pit_masked)
        results[case] = {"metadata": metadata, **result}
        (output / "results.json").write_text(json.dumps(results, indent=2) + "\n")
        for scene in ("quiet", "loaded"):
            values = sorted(ns for row in result["trials"]
                            if row["scene"] == scene and row["trial"] > 0
                            for ns in row["overshoot_ns"])
            print(f"{case} {scene} p95={values[ceil(.95 * len(values)) - 1]} ns "
                  f"max={max(values)} ns", flush=True)


if __name__ == "__main__":
    main()
