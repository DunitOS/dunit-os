#!/usr/bin/env python3
"""Measure DunitFS reads, writes, file resize and persistence."""

import argparse
import json
from pathlib import Path
import re
import shutil
from statistics import median
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
COMPILE = "exec /system/bin/tcc /assets/tcc/performance_dunitfs.c -o /tmp/dunitfs-bench"
READY = "[TERM-007] Starting main loop"
FILE_BYTES = 2 * 1024 * 1024
TRIALS = 6
CHUNKS = (4096, 65536)
RESIZE_PREFIX = 1536 * 1024 + 17
RESIZE_GROWN = FILE_BYTES - 9
DISK_DEVICES = {"ahci": "sda", "virtio": "vd0"}
# QMP backend IDs, distinct from Dunit's names for the guest disks.
BLOCK_DEVICES = {"ahci": "ide0-hd0", "virtio": "dunitscratch"}
BLOCK_STATS_FILE = "block-stats.json"
BLOCK_STATS_FIELDS = (
    "rd_operations", "wr_operations", "flush_operations", "rd_bytes", "wr_bytes",
    "rd_total_time_ns", "wr_total_time_ns", "flush_total_time_ns",
    "failed_rd_operations", "failed_wr_operations", "failed_flush_operations",
    "invalid_rd_operations", "invalid_wr_operations", "invalid_flush_operations",
)
RECORD = (
    r"\[DUNITFS-BENCH\] mode=(write|read) chunk=(\d+) trial=(\d+) bytes=(\d+)"
    r" calls=(\d+) ns=(\d+) fsync_ns=(\d+)(?:\r?\n|$)"
)
READAHEAD_RECORD = (
    r"\[DUNITFS-READAHEAD\] mode=(serial|interleaved) trial=(\d+) bytes=(\d+)"
    r" calls=(\d+) ns=(\d+)(?:\r?\n|$)"
)
VIRTIO_READ_EVENT = "virtio_blk_handle_read"
RESIZE_RECORD = (
    r"\[DUNITFS-RESIZE\] trial=(\d+) prefix=(\d+) grown=(\d+)"
    r" shrink_ns=(\d+) grow_ns=(\d+)(?:\r?\n|$)"
)


def contract(mode, bus, profile=False, resize=False):
    if mode == "setup":
        suite = "m7_installer_virtio" if bus == "virtio" else "m6_installer"
        return json.loads((ROOT / f"tools/{suite}_markers.json").read_text())
    suite = "m6_persist_write" if mode == "write" else "m6_persist_verify"
    spec = json.loads((ROOT / f"tools/{suite}_markers.json").read_text())
    spec.pop("description", None)
    run = f"exec /tmp/dunitfs-bench {mode}"
    success = "[DUNITFS-BENCH] writes synced" if mode == "write" else "[DUNITFS-BENCH] persisted bytes verified"
    if resize:
        run = f"exec /tmp/dunitfs-bench resize-{mode}"
        success = ("[DUNITFS-RESIZE] prefix, zero extension and fsync verified" if mode == "write"
                   else "[DUNITFS-RESIZE] reboot bytes and read-only fd verified")
    if profile:
        run += " profile"
        spec["required"].append("[IO-PROFILE]")
    else:
        spec["forbidden"].append("[IO-PROFILE]")
    persist = spec["run"]["cmd"][0]
    compiled = "[EXEC] /system/bin/tcc returned code=0"
    exited = "[EXEC] /tmp/dunitfs-bench returned code=0"
    persisted = "[EXEC] /app/musl_persist returned code=0"
    spec["run"]["cmd"] = [COMPILE, run, persist]
    spec["run"]["command_actions"] = {
        COMPILE: [{"wait_marker": "[EXEC] /system/bin/tcc returned code=", "timeout": 60}],
        run: [{"wait_marker": "[EXEC] /tmp/dunitfs-bench returned code=", "timeout": 90}],
        persist: [{"wait_marker": "[EXEC] /app/musl_persist returned code=", "timeout": 60}],
    }
    spec["required"] += [
        f"[DUNITFS] auto-mounted {DISK_DEVICES[bus]}", "[fsck.dunit] verdict=clean",
        compiled, exited, persisted, "[PROCESS-RUN] VFS handles clean",
        success,
    ]
    if mode == "write":
        spec["required"] += [
            "[DUNITFS-V2] torn-commit recovered", "[FSCK-TEST] write rejected ok",
            "[DUNITFS-V2] persist first-boot wrote content=DUNIT-PERSIST-V2",
        ]
    else:
        spec["required"].append("[DUNITFS-V2] persist reboot verified content=DUNIT-PERSIST-V2")
    spec["forbidden"] += [
        "[DUNITFS-BENCH] FAIL", "[LIBC-DURABLE] FAIL", "[PROCESS-RUN] VFS handles leaked",
        {"marker": "[USER-FAULT]", "after": READY},
    ]
    return spec


def readahead_contract(bus):
    run = "exec /tmp/dunitfs-bench readahead"
    device = DISK_DEVICES[bus]
    return {
        "run": {
            "config": "limine_test_terminal.conf",
            "cmd": [COMPILE, run],
            "command_actions": {
                COMPILE: [{"wait_marker": "[EXEC] /system/bin/tcc returned code=", "timeout": 60}],
                run: [{"wait_marker": "[EXEC] /tmp/dunitfs-bench returned code=", "timeout": 90}],
            },
        },
        "required": [
            READY, f"[DUNITFS] auto-mounted {device}", "[fsck.dunit] verdict=clean",
            "[DUNITFS-V2] persist reboot verified content=DUNIT-PERSIST-V2",
            "[EXEC] /system/bin/tcc returned code=0", "[EXEC] /tmp/dunitfs-bench returned code=0",
            "[DUNITFS-READAHEAD] streams, patch, fsync and extent reuse verified",
            "[PROCESS-RUN] VFS handles clean",
        ],
        "forbidden": [
            "[PANIC]", "[DUNITFS-BENCH] FAIL", "[PROCESS-RUN] VFS handles leaked",
            {"marker": "[USER-FAULT]", "after": READY},
        ],
    }


def samples(serial, mode):
    records = re.findall(RECORD, serial)
    if len(records) != TRIALS * len(CHUNKS) or serial.count("[DUNITFS-BENCH] mode=") != len(records):
        raise ValueError(f"{mode}: incomplete timing records")
    by_chunk = {chunk: [] for chunk in CHUNKS}
    for record_mode, *values in records:
        chunk, trial, size, calls, elapsed, sync = map(int, values)
        if record_mode != mode or chunk not in by_chunk or trial != len(by_chunk[chunk]):
            raise ValueError(f"{mode}: unexpected timing record {record_mode, values}")
        if size != FILE_BYTES or calls != size // chunk or not elapsed or bool(sync) != (mode == "write"):
            raise ValueError(f"{mode}: unexpected transfer or fsync count {values}")
        by_chunk[chunk].append({"trial": trial, "bytes": size, "calls": calls, "ns": elapsed, "fsync_ns": sync})
    if any(len(trials) != TRIALS for trials in by_chunk.values()):
        raise ValueError(f"{mode}: expected {TRIALS} timing records per chunk size")
    return {
        chunk: {
            "trials": trials,
            "median_ns": median(trial["ns"] for trial in trials[1:]),
            "median_fsync_ns": median(trial["fsync_ns"] for trial in trials[1:]),
        }
        for chunk, trials in by_chunk.items()
    }


def readahead_samples(serial):
    records = re.findall(READAHEAD_RECORD, serial)
    if len(records) != TRIALS * 2 or serial.count("[DUNITFS-READAHEAD] mode=") != len(records):
        raise ValueError("expected 12 complete read-ahead timing records")
    modes = {"serial": [], "interleaved": []}
    for index, (mode, *values) in enumerate(records):
        trial, size, calls, elapsed = map(int, values)
        expected_trial, within_trial = divmod(index, 2)
        # Match the order of run_readahead in the guest fixture, not just totals.
        expected_mode = ("serial", "interleaved")[(expected_trial + within_trial) % 2]
        if (trial, mode) != (expected_trial, expected_mode):
            raise ValueError(
                f"read-ahead order: expected {expected_mode} trial {expected_trial}, got {mode} trial {trial}"
            )
        if size != 512 * 1024 or calls != 1024 or not elapsed:
            raise ValueError(f"{mode}: unexpected read-ahead record {values}")
        modes[mode].append({"trial": trial, "bytes": size, "calls": calls, "ns": elapsed})
    if any(len(trials) != TRIALS for trials in modes.values()):
        raise ValueError("expected six trials for each read order")
    return {mode: {"trials": trials, "median_ns": median(trial["ns"] for trial in trials[1:])}
            for mode, trials in modes.items()}


def resize_samples(serial):
    rows = [tuple(map(int, row)) for row in re.findall(RESIZE_RECORD, serial)]
    if (serial.count("[DUNITFS-RESIZE] trial=") != len(rows)
            or [row[0] for row in rows] != list(range(TRIALS))
            or any((prefix, grown) != (RESIZE_PREFIX, RESIZE_GROWN) or min(shrink, grow) <= 0
                   for _, prefix, grown, shrink, grow in rows)):
        raise ValueError("missing or inconsistent resize work")
    trials = [{"trial": index, "shrink_ns": shrink, "grow_ns": grow}
              for index, _, _, shrink, grow in rows]
    return {"prefix_bytes": RESIZE_PREFIX, "grown_bytes": RESIZE_GROWN, "trials": trials,
            "median_shrink_ns": median(trial["shrink_ns"] for trial in trials[1:]),
            "median_grow_ns": median(trial["grow_ns"] for trial in trials[1:])}


def virtio_read_counts(trace):
    requests = sectors = 0
    with trace.open() as events:
        for line in events:
            event = re.fullmatch(rf"{VIRTIO_READ_EVENT} .+ nsectors ([0-9]+)\s*", line)
            if event is None:
                raise ValueError(f"unexpected VirtIO read event in {trace}")
            requests += 1
            sectors += int(event[1])
    if not requests or not sectors:
        raise ValueError(f"no VirtIO block reads in {trace}")
    return {"requests": requests, "sectors": sectors}


def block_stats_delta(report, device):
    """Summarize QEMU command-window counters for only the benchmark disk."""
    def snapshot(phase):
        rows = report.get(phase) if isinstance(report, dict) else None
        if not isinstance(rows, list) or not all(isinstance(row, dict) for row in rows):
            raise ValueError(f"invalid QMP block statistics snapshot: {phase}")
        matches = [row for row in rows if row.get("device") == device]
        if len(matches) != 1:
            raise ValueError(f"expected one QMP backend {device} in {phase}, got {len(matches)}")
        row = matches[0]
        stats = row.get("stats")
        if not isinstance(stats, dict):
            raise ValueError(f"missing counters for QMP backend {device} in {phase}")
        for field in BLOCK_STATS_FIELDS:
            value = stats.get(field)
            if type(value) is not int or value < 0:
                raise ValueError(f"invalid QMP counter {device}.{field} in {phase}")
        return row

    before = snapshot("before_commands")
    after = snapshot("after_commands")
    if any(before.get(key) != after.get(key) for key in ("node-name", "qdev")):
        raise ValueError(f"QMP backend {device} changed identity during the run")
    delta = {key: after["stats"][key] - before["stats"][key] for key in BLOCK_STATS_FIELDS}
    if any(value < 0 for value in delta.values()):
        raise ValueError(f"QMP counters went backwards for backend {device}")
    return {"device": device, "scope": "all guest commands after terminal readiness", "delta": delta}


def command_block_stats_delta(report, device, plan):
    """Strictly attribute disjoint windows; keep activity outside them visible."""
    if not isinstance(report, dict) or report.get("capture_status") != "complete" or "capture_error" in report:
        raise ValueError("command block-statistics capture is not complete")
    windows = report.get("command_windows_v1")
    if not isinstance(windows, list) or not plan or len(windows) != len(plan):
        raise ValueError("incomplete command block-statistics windows")
    identity = None
    previous = None

    def snapshot(rows, label):
        nonlocal identity, previous
        if not isinstance(rows, list) or not all(isinstance(row, dict) for row in rows):
            raise ValueError(f"invalid QMP block statistics snapshot: {label}")
        matches = [row for row in rows if row.get("device") == device]
        if len(matches) != 1:
            raise ValueError(f"expected one QMP backend {device} in {label}, got {len(matches)}")
        row = matches[0]
        keys = ("node-name", "qdev")
        current = tuple(row.get(key) for key in keys)
        for key, value in zip(keys, current, strict=True):
            if (type(value) is not str or not value.strip()
                    or sum(other.get(key) == value for other in rows) != 1):
                raise ValueError(f"missing or ambiguous QMP {key} for backend {device} in {label}")
        if identity is None:
            identity = current
        elif identity != current:
            raise ValueError(f"QMP backend {device} changed identity in {label}")
        stats = row.get("stats")
        if not isinstance(stats, dict):
            raise ValueError(f"missing counters for QMP backend {device} in {label}")
        for field in BLOCK_STATS_FIELDS:
            value = stats.get(field)
            if type(value) is not int or value < 0:
                raise ValueError(f"invalid QMP counter {device}.{field} in {label}")
            if previous is not None and value < previous[field]:
                raise ValueError(f"QMP counter {device}.{field} went backwards in {label}")
        previous = stats
        return stats

    def difference(before, after):
        return {field: after[field] - before[field] for field in BLOCK_STATS_FIELDS}

    aggregate_start = snapshot(report.get("before_commands"), "before_commands")
    scoped = []
    for ordinal, (window, (scope, command)) in enumerate(zip(windows, plan, strict=True)):
        if (not isinstance(window, dict) or type(window.get("ordinal")) is not int
                or window["ordinal"] != ordinal or window.get("command") != command):
            raise ValueError(f"unexpected QMP command window at ordinal {ordinal}")
        before = snapshot(window.get("before"), f"{scope}:before")
        after = snapshot(window.get("after"), f"{scope}:after")
        scoped.append({"ordinal": ordinal, "scope": scope, "command": command,
                       "delta": difference(before, after)})
    aggregate = difference(aggregate_start, snapshot(report.get("after_commands"), "after_commands"))
    accounted = {field: sum(window["delta"][field] for window in scoped) for field in BLOCK_STATS_FIELDS}
    gap = difference(accounted, aggregate)
    if any(value < 0 for value in gap.values()):
        raise ValueError("disjoint command deltas exceed the aggregate QMP counters")
    return {"device": device, "node-name": identity[0], "qdev": identity[1],
            "diagnostic_only": True, "aggregate_delta": aggregate, "command_windows": scoped,
            "unattributed_delta": gap, "has_failed_or_invalid_operations": any(
                value for key, value in aggregate.items() if key.startswith(("failed_", "invalid_")))}


def command_block_plan(markers):
    commands = tuple(markers["run"]["cmd"])
    allowed = tuple((COMPILE, f"exec /tmp/dunitfs-bench {workload}", f"exec /app/musl_persist {persist}")
                    for workload, persist in (("write", "write"), ("read", "verify"),
                                              ("resize-write", "write"), ("resize-read", "verify")))
    if commands not in allowed:
        raise ValueError("command attribution is limited to the exact DunitFS benchmark commands")
    scopes = ("fixture_compile", "benchmark", "persistence_check")
    return tuple(zip(scopes, commands, strict=True))


def phase_command_block_stats(folder, bus, plan):
    path = folder / BLOCK_STATS_FILE
    summary = command_block_stats_delta(json.loads(path.read_text(encoding="utf-8")), BLOCK_DEVICES[bus], plan)
    result = json.loads((folder / "result.json").read_text(encoding="utf-8"))
    if (not isinstance(result, dict) or result.get("ok") is not True
            or result.get("booted") is not True or result.get("markers_checked") is not True
            or type(result.get("exit_code")) is not int or result["exit_code"] != 0
            or result.get("missing_markers") != [] or result.get("forbidden_hits") != []):
        raise ValueError("QMP command windows lack a verified successful guest run")
    commands = result.get("commands")
    if not isinstance(commands, list) or len(commands) != len(plan):
        raise ValueError("QMP command windows lack all guest command results")
    prefixes = {
        "fixture_compile": "[EXEC] /system/bin/tcc returned code=",
        "benchmark": "[EXEC] /tmp/dunitfs-bench returned code=",
        "persistence_check": "[EXEC] /app/musl_persist returned code=",
    }
    for actual, (scope, command) in zip(commands, plan, strict=True):
        if (not isinstance(actual, dict) or actual.get("command") != command
                or actual.get("timed_out") is not False or type(actual.get("serial_output")) is not str):
            raise ValueError(f"incomplete guest command result for {scope}")
        returns = [line for line in actual["serial_output"].splitlines()
                   if line.startswith("[EXEC] ") and " returned code=" in line]
        if returns != [prefixes[scope] + "0"]:
            raise ValueError(f"missing or ambiguous scoped command completion for {scope}")
    summary["snapshots"] = BLOCK_STATS_FILE
    return summary


def phase_block_stats(folder, bus):
    path = folder / BLOCK_STATS_FILE
    result = block_stats_delta(json.loads(path.read_text(encoding="utf-8")), BLOCK_DEVICES[bus])
    result["snapshots"] = BLOCK_STATS_FILE
    return result


def disk_args(bus, disk):
    if bus == "virtio":
        return [
            "--qemu-arg=-drive", f"--qemu-arg=file={disk},format=raw,if=none,id=dunitscratch",
            "--qemu-arg=-device",
            "--qemu-arg=virtio-blk-pci,drive=dunitscratch,disable-modern=on,disable-legacy=off",
        ]
    return ["--qemu-arg=-drive", f"--qemu-arg=file={disk},format=raw,if=ide"]


def run_phase(args, iso, folder, markers, disk=None, trace=None):
    folder.mkdir(parents=True, exist_ok=True)
    manifest = folder / "markers.json"
    manifest.write_text(json.dumps(markers, indent=2) + "\n")
    source = ["--iso", str(iso)] if iso else ["--build"]
    drive = disk_args(args.bus, disk) if disk is not None else []
    tracing = []
    if trace is not None:
        events = folder / "events"
        events.write_text(VIRTIO_READ_EVENT + "\n")
        tracing = [
            "--qemu-arg=-trace", f"--qemu-arg=events={events}",
            "--qemu-arg=-D", f"--qemu-arg={trace}",
        ]
    metadata = folder / "metadata.json"
    counters = ["--block-stats-file", str(folder / BLOCK_STATS_FILE)] if args.block_stats and disk else []
    command_windows = bool(counters) and getattr(args, "block_stats_command_windows", False)
    if command_windows:
        counters.append("--block-stats-command-windows")
    argv = [
        sys.executable, str(ROOT / "tools/qemu_test.py"), *source, *drive, *tracing, *counters,
        "--markers-file", str(manifest), "--workdir", str(folder),
        "--performance-record", str(metadata), "--qmp-transport", "stdio",
        "--accel", args.accel, "--cpus", str(args.cpus), "--boot-timeout", "150",
        "--cmd-timeout", "100", "--timeout", "400",
    ]
    if command_windows:
        with (folder / "result.json").open("x", encoding="utf-8") as result:
            subprocess.run([*argv, "--json"], cwd=ROOT, check=True, stdout=result, text=True)
    else:
        subprocess.run(argv, cwd=ROOT, check=True)
    return (folder / "qemu-serial.full.log").read_text(), json.loads(metadata.read_text())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--iso", type=Path, help="reuse a smoke ISO containing the DunitFS fixture")
    parser.add_argument("--output", type=Path, default=ROOT / "build/performance/op8-dunitfs")
    parser.add_argument("--accel", choices=("tcg", "kvm"), default="tcg")
    parser.add_argument("--cpus", type=int, default=4)
    parser.add_argument("--bus", choices=DISK_DEVICES, default="ahci")
    parser.add_argument("--readahead-disk", type=Path,
                        help="benchmark read-ahead on a copy of a disk prepared by this tool")
    parser.add_argument("--trace-virtio-reads", action="store_true",
                        help="count VirtIO block reads across the read-ahead boot")
    parser.add_argument("--profile", action="store_true",
                        help="profile sequential I/O syscalls and controller lock wait and hold")
    parser.add_argument("--block-stats", action="store_true",
                        help="retain QMP scratch-disk counters for each workload boot")
    parser.add_argument("--block-stats-command-windows", action="store_true",
                        help="attribute scratch-disk counters around each fixture command (diagnostic only)")
    parser.add_argument("--resize", action="store_true", help="measure file shrink and zero extension")
    args = parser.parse_args()
    if args.trace_virtio_reads and (args.bus != "virtio" or not args.readahead_disk):
        parser.error("--trace-virtio-reads requires --bus virtio and --readahead-disk")
    if args.profile and args.readahead_disk:
        parser.error("--profile requires a sequential I/O run")
    if args.resize and (args.readahead_disk or args.profile):
        parser.error("--resize selects its own workload")
    if args.block_stats_command_windows and (not args.block_stats or not args.iso
                                             or args.profile or args.readahead_disk):
        parser.error("--block-stats-command-windows requires a prebuilt --iso and --block-stats, "
                     "without --profile or --readahead-disk")
    output = args.output.resolve()
    iso = args.iso.resolve() if args.iso else None
    if args.readahead_disk:
        output.mkdir(parents=True, exist_ok=True)
        trace = output / "block.trace" if args.trace_virtio_reads else None
        with tempfile.TemporaryDirectory(prefix="scratch-", dir=output) as scratch:
            disk = Path(scratch) / "dunitfs.img"
            shutil.copyfile(args.readahead_disk, disk)
            serial, metadata = run_phase(args, iso, output, readahead_contract(args.bus), disk, trace=trace)
        results = {"scenes": readahead_samples(serial), "metadata": metadata}
        if args.block_stats:
            results["block_stats"] = phase_block_stats(output, args.bus)
        if trace is not None:
            results["virtio_read_counts"] = virtio_read_counts(trace)
        (output / "results.json").write_text(json.dumps(results, indent=2) + "\n")
        return
    disk = output / "setup/dunit-scratch.img"
    if disk.exists():
        parser.error(f"scratch disk already exists at {disk}. Select a fresh --output directory.")
    results = {}
    if args.block_stats_command_windows:
        results["measurement_mode"] = "command-block-attribution-diagnostic"
    for mode in ("setup", "write", "read"):
        folder = output / mode
        markers = contract(mode, args.bus, args.profile, args.resize)
        plan = ()
        if args.block_stats_command_windows and mode != "setup":
            plan = command_block_plan(markers)
            markers["run"]["block_stats_commands"] = [command for _, command in plan]
        serial, metadata = run_phase(args, iso, folder, markers, None if mode == "setup" else disk)
        if iso is None:
            iso = ROOT / "build/microkernel.iso"
        results[mode] = {"metadata": metadata}
        if plan:
            results[mode]["command_block_stats"] = phase_command_block_stats(folder, args.bus, plan)
        elif args.block_stats and mode != "setup":
            results[mode]["block_stats"] = phase_block_stats(folder, args.bus)
        if args.resize:
            if mode == "write":
                timed = resize_samples(serial)
                if not plan:
                    results[mode]["resize"] = timed
        elif mode != "setup":
            timed = samples(serial, mode)
            if not plan:
                results[mode]["chunks"] = timed
            if args.profile:
                from ipc_contention_bench import profiles
                expected = {"bulk_write", "fsync"} if mode == "write" else {"bulk_read"}
                expected.add(f"{args.bus}_transfer")
                results[mode]["profiles"] = profiles(serial, args.cpus, expected)
    (output / "results.json").write_text(json.dumps(results, indent=2) + "\n")


if __name__ == "__main__":
    main()
