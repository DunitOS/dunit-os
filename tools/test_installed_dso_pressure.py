#!/usr/bin/env python3
"""Measure a RO installed-System DSO pair on OVMF/AHCI or supplemental BIOS/AHCI."""
from __future__ import annotations

import argparse
import hashlib
import json
from pathlib import Path
import re
import statistics
import struct
import subprocess
import sys
import tempfile

from build_installed_native_c import build_environment, verify_elf
from check_userspace_elf import check
from install_disk import SECTOR_SIZE, format_dunitfs
from installed_system import load_installed_system
from test_installed_disk_root import INSTALLED, RECOVERY, digest, run
from test_installed_session import (
    INIT, INIT_BOOT, PROMPT, SESSION, TERMINAL_READY, copy_image, install_new,
    installed_options, named_regular, require_rescue_inventory,
)
from test_installed_system_ldso import ROOT, SYSROOT, check_addon_plan, dynamic_artifacts

SUPERVISOR = "/system/bin/dso_p2"
WORKER = "/system/bin/dso_p2_worker"
DSO_A = "/system/lib/libdunit_p2_pressure.so"
DSO_B = "/system/lib/libdunit_p2_pressure_copy.so"
PAYLOAD = 2 * 1024 * 1024
PRESSURE = 256 * 1024 * 1024
HEADROOM = 64 * 1024 * 1024
MEM = "512M"
MARK = "[DSO-P2]"
PHASES = ("guest-cold", "post-prime")
CASES = tuple((control, load, "serial") for load in ("idle", "pressure")
              for control in ("same", "distinct"))
PAIR = ("same", "pressure", "pair")
BIOS_RUNS = 5
BIOS_WORKDIR = "bios-ahci-kvm"
FIRMWARES = {"uefi": ("UEFI", "OVMF"), "bios": ("BIOS", "QEMU default BIOS")}
FIRMWARE_LINE = re.compile(r"^\[BOOT\] firmware=([^\r\n]+)\r?$", re.MULTILINE)
FIELDS = ("spawn_to_both_elf_hashes_ns", "first_dso_ready_ns", "both_dso_ready_ns",
          "pmm_free_before_dso", "pmm_free_first_dso", "pmm_free_both_dso", "pmm_free_after_reap")
RECORD = re.compile(r"^(?:(?:\[STDOUT\]|\[STDERR\]) )?\[DSO-P2\] (.*)$")


def require(ok, message):
    if not ok:
        raise ValueError(message)


def series_plan(firmware, accel, repeats, functional, pair):
    if firmware == "bios":
        require(accel == "kvm" and not functional and repeats == BIOS_RUNS,
                "supplemental BIOS requires --accel kvm and exactly five boots for every condition")
        return BIOS_RUNS, CASES + (PAIR,)
    if functional:
        require(accel == "tcg", "--functional is a TCG-only smoke")
        return 1, CASES + ((PAIR,) if pair else ())
    require(5 <= repeats <= 99, "--repeats must be between 5 and 99")
    return repeats, CASES + ((PAIR,) if pair else ())


def series_workdir(parent, firmware):
    parent = parent.resolve()
    require(not parent.is_relative_to("/dev"), "workdir must not refer to a host device directory")
    require(BIOS_WORKDIR not in parent.parts, "pass the workdir parent, not the reserved BIOS lane")
    if firmware == "bios":
        parent = parent / BIOS_WORKDIR
        require(not parent.is_symlink(), "BIOS lane must not be a symlink")
    return parent


def firmware_arguments(firmware):
    return ["--uefi"] if firmware == "uefi" else []


def firmware_proof(firmware, serial, qemu_command):
    marker, name = FIRMWARES[firmware]
    require(FIRMWARE_LINE.findall(serial) == [marker],
            f"missing or conflicting exact [BOOT] firmware={marker} witness")
    # qemu_test uses either the default QEMU PC BIOS without any pflash
    # drives or its two-drive, fresh-VARS OVMF setup. Do not mix the lanes or
    # infer which firmware ran from QEMU flags alone.
    require(isinstance(qemu_command, list) and bool(qemu_command)
            and all(isinstance(arg, str) for arg in qemu_command),
            "missing recorded QEMU command")
    pflash = [arg for flag, arg in zip(qemu_command, qemu_command[1:])
              if flag == "-drive" and "if=pflash" in arg.split(",")]
    require(not any(arg.partition("=")[0] == "-bios" for arg in qemu_command),
            "unexpected explicit QEMU BIOS override")
    if firmware == "uefi":
        require(len(pflash) == 2
                and pflash[0].startswith("if=pflash,format=raw,unit=0,readonly=on,file=")
                and pflash[1].startswith("if=pflash,format=raw,unit=1,file="),
                "UEFI trial must use QEMU OVMF CODE and fresh VARS pflash")
    else:
        require(not pflash, "supplemental BIOS trial must use default QEMU BIOS without pflash")
    return {"selector": firmware, "boot_marker": f"[BOOT] firmware={marker}",
            "firmware_source": name}


def pattern(left, right):
    return bytes([left]) * (PAYLOAD // 2) + bytes([right]) * (PAYLOAD // 2)


def fnv64(data):
    value = 14695981039346656037
    for byte in data:
        value = ((value ^ byte) * 1099511628211) & ((1 << 64) - 1)
    return f"{value:016x}"


def number(token):
    require(token.isascii() and 1 <= len(token) <= 20 and token.isdecimal(), "bad numeric field")
    value = int(token)
    require(value < 1 << 64, "numeric field outside u64")
    return value


def parse_sample(serial, sample_id, case, payload_hashes):
    ordered = []
    observed = {}
    for line in serial.splitlines():
        match = RECORD.fullmatch(line)
        if not match:
            continue
        fields = match[1].split()
        require(len(fields) >= 2 and fields[0] == sample_id, "unexpected or failed sample record")
        name, values = fields[1], fields[2:]
        if name in observed:
            require(values == observed[name], "conflicting mirrored sample record")
        else:
            observed[name] = values
            ordered.append(name)
    require(ordered == ["begin", *PHASES, "done"], "missing, additional, or out-of-order sample records")

    begin = observed["begin"]
    require(len(begin) == 6 and tuple(begin[:3]) == case, "sample condition mismatch")
    pressure, before, loaded = map(number, begin[3:])
    require(pressure == (PRESSURE if case[1] == "pressure" else 0), "pressure size mismatch")
    if pressure:
        require(before >= pressure + HEADROOM and before >= loaded + pressure,
                "resident pressure not witnessed with required headroom")
    done = observed["done"]
    require(len(done) == 2, "wrong final measurement shape")
    before_unmap, released = map(number, done)
    if pressure:
        require(released >= before_unmap + pressure, "pressure release not witnessed by PMM")

    rows = {}
    pids = set()
    for phase in PHASES:
        values = observed[phase]
        require(len(values) == 4 + len(FIELDS), "wrong phase measurement shape")
        first_pid, second_pid = map(number, values[:2])
        require(0 < first_pid < 1 << 31 and 0 < second_pid < 1 << 31
                and first_pid != second_pid and not {first_pid, second_pid} & pids,
                "phase did not identify two distinct live processes")
        pids.update((first_pid, second_pid))
        require(tuple(values[2:4]) == payload_hashes, "ELF or DSO payload checksum mismatch")
        sample = dict(zip(FIELDS, map(number, values[4:]), strict=True))
        if case[2] == "pair":
            require(sample["first_dso_ready_ns"] == sample["pmm_free_first_dso"] == 0,
                    "simultaneous release must not attribute per-worker metrics")
            sample["first_dso_ready_ns"] = sample["pmm_free_first_dso"] = None
        else:
            require(sample["first_dso_ready_ns"] <= sample["both_dso_ready_ns"],
                    "first completion after both workers")
        limit = int(MEM.removesuffix("M")) * 1024 * 1024
        require(all(value is None or value <= limit for key, value in sample.items() if key.startswith("pmm_")),
                "PMM snapshot exceeds fixed guest memory")
        start = sample["pmm_free_before_dso"]
        first = sample["pmm_free_first_dso"]
        both = sample["pmm_free_both_dso"]
        sample["pmm_marginal_first_bytes"] = None if first is None else start - first
        sample["pmm_marginal_second_bytes"] = None if first is None else first - both
        sample["pmm_pair_used_bytes"] = start - both
        sample["pmm_reaped_bytes"] = sample["pmm_free_after_reap"] - both
        sample["workers"] = [first_pid, second_pid]
        rows[phase] = sample
    return {"id": sample_id, "case": case, "phases": rows, "pressure": {
        "bytes": pressure, "pmm_free_initial": before, "pmm_free_loaded": loaded,
        "pmm_free_before_unmap": before_unmap, "pmm_free_after_unmap": released,
    }}


def aggregate(samples, cases, repeats, *, functional=False, firmware=None):
    require(not functional or repeats == 1, "functional mode is one boot per condition")
    require(functional or repeats >= 5, "benchmark requires at least five boots per condition")
    require(len(set(row["id"] for row in samples)) == len(samples), "sample ID was reused")
    require(len(samples) == len(cases) * repeats, "incomplete sample series")
    identities = [row["identity"] for row in samples if "identity" in row]
    if identities:
        require(len(identities) == len(samples) and all(item == identities[0] for item in identities),
                "mixed firmware, image, QEMU, guest topology, or clock series")
    if firmware is not None:
        require(identities and all(item.get("firmware", {}).get("selector") == firmware for item in identities),
                "series lacks proof of the selected firmware")
    groups = {}
    for case in cases:
        selected = [row for row in samples if row["case"] == case]
        require(len(selected) == repeats, "condition has the wrong number of boots")
        phases = {}
        for phase in PHASES:
            metrics = {}
            keys = (*FIELDS, "pmm_marginal_first_bytes", "pmm_marginal_second_bytes",
                    "pmm_pair_used_bytes", "pmm_reaped_bytes")
            for key in keys:
                values = [row["phases"][phase][key] for row in selected]
                if all(value is None for value in values):
                    metrics[key] = None
                    continue
                require(all(value is not None for value in values), "mixed schedule-dependent metrics")
                center = statistics.median(values)
                metrics[key] = {"median": center, "min": min(values), "max": max(values),
                                "mad": statistics.median(abs(value - center) for value in values)}
            phases[phase] = metrics
        groups["-".join(case)] = phases
    return groups


def payload_in_ro_load(data, expected):
    offset = data.find(expected)
    if offset < 0:
        return False
    phoff, = struct.unpack_from("<Q", data, 32)
    phnum, = struct.unpack_from("<H", data, 56)
    for index in range(phnum):
        kind, flags, start, _, _, size, _, _ = struct.unpack_from("<IIQQQQQQ", data, phoff + index * 56)
        if kind == 1 and flags == 4 and start <= offset and offset + len(expected) <= start + size:
            return True
    return False


def compile_fixture(directory):
    compiler = ROOT / SYSROOT / "bin/dunit-cc"
    require(compiler.is_file(), "build the pinned installed-native-c sysroot first")
    source = "userspace/ctests/dunit_system_dso_pressure.c"
    programs = {path: directory / Path(path).name for path in (SUPERVISOR, WORKER, DSO_A)}
    common = [str(compiler), "-O2", "-Wall", "-Wextra", "-Werror"]
    run(*common, "-Wl,-z,noexecstack", source, "-o", str(programs[SUPERVISOR]))
    run(*common, "-DP2_WORKER", "-dynamic", "-Wl,-z,relro,-z,now,--enable-new-dtags,-rpath,/system/lib",
        source, "-o", str(programs[WORKER]))
    run(*common, "-shared", f"-Wl,-z,relro,-z,now,-soname,{Path(DSO_A).name}",
        "userspace/ctests/dso_disk_pressure.c", "-o", str(programs[DSO_A]))
    env = build_environment()
    check(programs[SUPERVISOR].read_bytes())
    verify_elf(programs[WORKER], 3, True, True, {"libc.so"}, env)
    verify_elf(programs[DSO_A], 3, False, False, set(), env)
    fixture = {path: file.read_bytes() for path, file in programs.items()}
    for path, expected in ((WORKER, pattern(0x39, 0x55)), (DSO_A, pattern(0x63, 0xb2))):
        require(payload_in_ro_load(fixture[path], expected), "2 MiB payload is not in exactly a read-only LOAD")
    return {**fixture, DSO_B: fixture[DSO_A]}


def verify_dso_nodes(image, partition, dso):
    """Prove that the two identical DSOs are really distinct v2 nodes/extents."""
    start, sectors = partition
    with image.open("rb") as stream:
        stream.seek(start * SECTOR_SIZE)
        header = stream.read(SECTOR_SIZE)
        require(header[:8] == b"DUNITFS2" and struct.unpack_from("<IIQQ", header, 8)
                == (2, SECTOR_SIZE, sectors, 1), "expected fresh v2 System")
        active, nodes, node_size, bitmap = struct.unpack_from("<IIII", header, 32)
        slot0, _, data_start = struct.unpack_from("<QQQ", header, 64)
        require((active, nodes, node_size) == (0, 64, 256) and 2 <= slot0 < data_start,
                "unexpected System node table")
        stream.seek((start + slot0 + bitmap) * SECTOR_SIZE)
        table = stream.read(nodes * node_size)
        require(len(table) == nodes * node_size, "short System node table")
        found = {}
        for index in range(nodes):
            row = table[index * node_size:(index + 1) * node_size]
            name_size, = struct.unpack_from("<H", row, 128)
            name = b"/" + row[132:132 + name_size]
            if name not in (DSO_A.encode(), DSO_B.encode()):
                continue
            require(name not in found and struct.unpack_from("<BBHB", row) == (1, 1, 0o644, 1),
                    "control payload needs a distinct regular nonexecutable node")
            length, = struct.unpack_from("<Q", row, 8)
            extent, blocks = struct.unpack_from("<QQ", row, 32)
            require(data_start <= extent < extent + blocks <= sectors and length == len(dso)
                    and blocks == (length + SECTOR_SIZE - 1) // SECTOR_SIZE, "invalid DSO fixture extent")
            stream.seek((start + extent) * SECTOR_SIZE)
            require(stream.read(length) == dso, "control DSO differs from compiled target artifact")
            found[name] = (index, extent, extent + blocks)
    require(len(found) == 2, "missing duplicate DSO node")
    first, second = sorted(found.values(), key=lambda row: row[1])
    require(first[0] != second[0] and first[2] <= second[1], "the control DSOs unexpectedly alias")
    return [{"path": name.decode(), "node": index, "first_sector": block, "sectors": end - block}
            for name, (index, block, end) in sorted(found.items())]


def boot_trial(logdir, image, firmware, accel, sample_id, case, payload_hashes):
    logdir.mkdir()
    cmd = f"{SUPERVISOR} {sample_id} {' '.join(case)}"
    done = f"{MARK} {sample_id} done "
    marker = logdir / "markers.json"
    firmware_marker, firmware_source = FIRMWARES[firmware]
    marker.write_text(json.dumps({
        "description": f"Installed System DSO pressure: {firmware_source}/AHCI",
        "run": {"cmd": [cmd], "command_actions": {cmd: [{"wait_marker": done, "timeout": 180}]}},
        "required": [TERMINAL_READY, f"[BOOT] firmware={firmware_marker}", SESSION, INIT_BOOT, PROMPT, done],
        "forbidden": [RECOVERY, INSTALLED, "[PANIC]", "[USER-FAULT]", f"{MARK} FAIL",
                      INIT + "terminal faulted", INIT + "provisioning failed",
                      "Error loading shared library"],
    }) + "\n", encoding="utf-8")
    performance = logdir / "performance.json"
    result = subprocess.run([
        sys.executable, "tools/qemu_test.py", "--disk", str(image), "--disk-bus", "ahci",
        *firmware_arguments(firmware),
        "--accel", accel, "--cpus", "4", "--mem", MEM, "--qmp-transport", "stdio",
        "--workdir", str(logdir), "--markers-file", str(marker), "--ready-marker", PROMPT,
        "--boot-timeout", "180", "--timeout", "420", "--cmd-timeout", "200", "--settle", "2",
        "--qemu-arg=-nic", "--qemu-arg=none",
        "--performance-record", str(performance), "--block-stats-file", str(logdir / "block-stats.json"), "--json",
    ], cwd=ROOT, capture_output=True, text=True, timeout=450)
    (logdir / "result.json").write_text(result.stdout, encoding="utf-8")
    (logdir / "runner-stderr.log").write_text(result.stderr, encoding="utf-8")
    require(result.returncode == 0, f"guest failed; see {logdir}")
    serial = (logdir / "qemu-serial.full.log").read_text(encoding="utf-8")
    sample = parse_sample(serial, sample_id, case, payload_hashes)
    metadata = json.loads(performance.read_text(encoding="utf-8"))
    guest = metadata["guest"]
    firmware_evidence = firmware_proof(firmware, serial, guest.get("qemu_command"))
    qemu_version = metadata["tools"].get("qemu")
    require(isinstance(qemu_version, str) and bool(qemu_version.strip()), "missing exact QEMU version")
    require(guest["machine"] == f"q35,accel={accel}" and guest["requested_vcpus"] == 4
            and guest["emulator_vcpus"] == 4 and guest["dispatch_cpus"] > 0
            and metadata["clock"]["guest_resolution_ns"] > 0, "guest profile or clock evidence missing")
    sample["identity"] = {
        "image_sha256": metadata["image"]["sha256"],
        "qemu": qemu_version,
        "firmware": firmware_evidence,
        "kernel_online_cpus": guest["kernel_online_cpus"],
        "kernel_scheduler": guest["kernel_scheduler"],
        "dispatch_cpus": guest["dispatch_cpus"],
        "clock_source": metadata["clock"]["guest_source"],
        "clock_resolution_ns": metadata["clock"]["guest_resolution_ns"],
    }
    sample["parallel_dispatch_available"] = case[2] == "pair" and guest["dispatch_cpus"] >= 2
    return sample


def write_measurements(path, report, system_hash, esp_hash):
    path.write_text(json.dumps({**report, "system_sha256": system_hash.hex(),
                               "esp_sha256": esp_hash.hex()}, indent=2) + "\n", encoding="utf-8")

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--accel", choices=("tcg", "kvm"), default="tcg")
    parser.add_argument("--firmware", choices=FIRMWARES, default="uefi",
                        help="UEFI reference (default) or independent 25-boot BIOS/AHCI/KVM supplement")
    parser.add_argument("--repeats", type=int, default=5)
    parser.add_argument("--functional", action="store_true", help="TCG, one boot per condition, not a series")
    parser.add_argument("--pair", action="store_true", help="include independent same-DSO simultaneous release row")
    parser.add_argument("--validate-artifacts", action="store_true", help="compile/verify only; no disk image or VM")
    parser.add_argument("--workdir", type=Path, default=ROOT / "build/installed-dso-pressure")
    args = parser.parse_args()
    try:
        repeats, case_set = series_plan(args.firmware, args.accel, args.repeats, args.functional, args.pair)
        workdir = series_workdir(args.workdir, args.firmware)
    except ValueError as error:
        parser.error(str(error))
    workdir.mkdir(parents=True, exist_ok=True)
    logs = Path(tempfile.mkdtemp(prefix="run-", dir=workdir))
    print(f"{MARK} logs in {logs}", flush=True)

    dynamic, native_evidence = dynamic_artifacts()
    fixture = compile_fixture(logs)
    payload_hashes = (fnv64(pattern(0x39, 0x55)), fnv64(pattern(0x63, 0xb2)))
    report = {"native": native_evidence,
              "fixture_sha256": {path: hashlib.sha256(data).hexdigest() for path, data in fixture.items()},
              "payload_fnv64": payload_hashes, "rss": "not measured", "cache_hit_rate": "not measured"}
    (logs / "artifacts.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    if args.validate_artifacts:
        return
    with tempfile.TemporaryDirectory(prefix="images-", dir=logs) as path:
        folder = Path(path)
        stock = folder / "stock.img"
        parts = install_new(stock, [*installed_options(3), "--installed-native-c-v1"])
        require(set(parts) == {1, 2, 3}, "expected ESP, System and Data")
        require_rescue_inventory(stock, parts[1], folder)
        report["rescue_archive_bytes"] = (folder / "rescue-initrd.img").stat().st_size
        size = parts[2][1] * SECTOR_SIZE
        base = load_installed_system(ROOT, size)
        spec = load_installed_system(ROOT, size, native_c_v1=True)
        check_addon_plan(base, spec, dynamic)
        require(not spec.system_files.keys() & fixture.keys(), "fixture overlaps production paths")
        esp_hash, data_hash = (digest(stock, parts[part]) for part in (1, 3))
        format_dunitfs(stock, *parts[2], {**spec.system_files, **fixture}, directories=spec.system_directories,
                       executables=spec.executables | {SUPERVISOR, WORKER})
        report["control_dso_nodes"] = verify_dso_nodes(stock, parts[2], fixture[DSO_A])
        system_hash = digest(stock, parts[2])
        require(digest(stock, parts[1]) == esp_hash and digest(stock, parts[3]) == data_hash,
                "test overlay changed ESP or Data")
        samples = []
        for iteration in range(repeats):
            # Rotate treatments to avoid a fixed host cache/load bias. Never drop host caches.
            cases = case_set[iteration % len(case_set):] + case_set[:iteration % len(case_set)]
            for case in cases:
                sample_id = f"r{len(samples):04d}"
                image = folder / f"{sample_id}.img"
                try:
                    copy_image(stock, image)
                    named_regular(image)
                    sample = boot_trial(logs / sample_id, image, args.firmware, args.accel, sample_id, case, payload_hashes)
                    require(digest(image, parts[1]) == esp_hash and digest(image, parts[2]) == system_hash,
                            "guest altered protected System or ESP")
                    samples.append(sample)
                    print(f"{MARK} {sample_id} {' '.join(case)} passed", flush=True)
                finally:
                    image.unlink(missing_ok=True)
        report.update({"accelerator": args.accel, "firmware": FIRMWARES[args.firmware][1], "disk_bus": "ahci",
                       "series_lane": BIOS_WORKDIR if args.firmware == "bios" else "uefi-ahci",
                       "supplemental_only": args.firmware == "bios",
                       "image_profile": "installed Minimal + native C v1 + private fixture overlay",
                       "guest_ram": MEM, "samples": samples,
                       "series": "functional" if args.functional else "per-condition repeated boots",
                       "interpretation": "Guest-cold and same-VM post-prime only; host cache uncontrolled. "
                                         "PMM is global and page-granular, not RSS. Pair releases two gates, "
                                         "not proof of overlapped execution. Timing does not assert a speed gain. "
                                         "The BIOS supplement cannot qualify strict UEFI.",
                       "metrics": aggregate(samples, case_set, repeats, functional=args.functional,
                                            firmware=args.firmware)})
        write_measurements(logs / "measurements.json", report, system_hash, esp_hash)


if __name__ == "__main__":
    main()
