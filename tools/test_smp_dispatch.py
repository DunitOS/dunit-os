#!/usr/bin/env python3
"""Run OP4 guest workloads and compare two-worker spans across KVM topologies."""
import argparse
import json
import re
import statistics
import subprocess
import sys
from pathlib import Path

from dunit_cli import ROOT


def read_manifest(name):
    return json.loads((ROOT / f"tools/{name}_markers.json").read_text())


def manifest(cpus):
    suite = read_manifest("smp_overlap")
    if cpus == 1:
        suite["run"]["cmd"] = [
            command + " single" if command in ("exec /tmp/smp-overlap", "exec /tmp/smp-stop")
            else command
            for command in suite["run"]["cmd"]
        ]
        suite["required"].remove("[SMP-DISPATCH] dispatch_cpus=")
        suite["required"].remove("[SMP-OVERLAP] checked work overlapped on different CPUs OK")
        suite["required"].append("[SMP-OVERLAP] single CPU checked work OK")
        suite["forbidden"].append("[SMP-DISPATCH] dispatch_cpus=")
    else:
        suite["required"].append(f"[SMP-DISPATCH] dispatch_cpus={cpus}")
    for name in ("futex", "m6_musl_thread", "m6_cond", "m6_thread_stress", "m6_ipc_fd", "waitset"):
        extra = read_manifest(name)
        suite["run"]["cmd"].extend(extra["run"]["cmd"])
        for key in ("required", "forbidden"):
            suite[key].extend(extra[key])
    suite["run"]["command_actions"] = {
        command: [{"wait_marker": f"[EXEC] {command.split()[1]} returned code=0", "timeout": 100}]
        for command in suite["run"]["cmd"]
    }
    return suite


def median_span_ns(serial):
    trials = re.findall(
        r"\[SMP-OVERLAP\] trial=(\d+) .*start=(\d+),(\d+) end=(\d+),(\d+) checksum=9007160971231232",
        serial,
    )
    if [int(trial[0]) for trial in trials] != list(range(6)):
        raise ValueError("expected six checked overlap trials")
    return statistics.median(
        max(int(end0), int(end1)) - min(int(start0), int(start1))
        for _, start0, start1, end0, end1 in trials[1:]
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--reuse-image", action="store_true")
    parser.add_argument("--output", type=Path, default=ROOT / "build/performance/smp-dispatch")
    args = parser.parse_args()
    baseline = None
    for cpus in (1, 2, 4, 8):
        output = args.output.resolve() / str(cpus)
        output.mkdir(parents=True, exist_ok=True)
        contract = output / "markers.json"
        contract.write_text(json.dumps(manifest(cpus), indent=2) + "\n")
        command = [
            sys.executable, str(ROOT / "tools/qemu_test.py"),
            "--markers-file", str(contract), "--accel", "kvm", "--cpus", str(cpus),
            "--workdir", str(output), "--performance-record", str(output / "metadata.json"),
            "--post-boot-delay", "2", "--settle", "2", "--cmd-timeout", "100",
            "--timeout", "420", "--boot-timeout", "120",
        ]
        if cpus == 1 and not args.reuse_image:
            command.append("--build")
        with (output / "run.log").open("w") as log:
            subprocess.run(command, cwd=ROOT, stdout=log, stderr=subprocess.STDOUT, check=True)
        serial = (output / "qemu-serial.full.log").read_text()
        if serial.count("[USER-FAULT]") != (5 if cpus == 1 else 6):
            raise ValueError(f"unexpected user faults on {cpus} vCPUs")
        median = median_span_ns(serial)
        if baseline is None:
            baseline = median
        print(f"{cpus} vCPU: {median / 1e6:.3f} ms, {baseline / median:.2f}x vs 1 vCPU", flush=True)


if __name__ == "__main__":
    main()
