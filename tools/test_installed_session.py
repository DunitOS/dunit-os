#!/usr/bin/env python3
"""Verify installed-system-v1 independently of the ESP rescue and legacy Minimal.

Build Minimal including init before running this harness (INSTALLED_SYSTEM_V1=1).
All QEMU boots use qemu_test.py and private regular files. Host-triggered resets
are verified by QMP; they are neither guest-initiated nor power-loss tests.
"""

from __future__ import annotations

import argparse
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import stat
import subprocess
import sys
import tempfile

from install_disk import SECTOR_SIZE, archive_entries, format_dunitfs, partition_ranges
from test_installed_disk_root import FAT_CONFIG, FAT_INITRD, INSTALLED, RECOVERY, digest, run

ROOT = Path(__file__).resolve().parents[1]
GUEST = "dunit_session_guest"
GUEST_PATH = f"/system/bin/{GUEST}"
INIT_PATH = "/system/bin/init"
TERMINAL_PATH = "/system/bin/dsh"
TERMINAL_MANIFEST = "/system/services/terminal.toml"
CALC_PATH = "/apps/calc/bin/calc"
LAYOUT_PATH = "/system/share/dunit-layout.v1"
LAYOUT = b"DUNIT-LAYOUT-V1\n"
V3_ASSETS = "/system/share/p2-v3"
V3_WITNESS = "immutable System v3 asset 069"
V3_WITNESS_PATH = f"{V3_ASSETS}/asset-069.txt"
SESSION = "[DUNIT-ROOT] session-v1 system=read-only data=/persist tmp=volatile"
INIT_BOOT = f"[INSTALLED-SESSION] init path={INIT_PATH} pid="
INIT = "[INIT] installed-system-v1: "
PROMPT = "dsh / $ "
TERMINAL_READY = "[TERM-007] Starting main loop"
GUEST_MARK = "[SESSION-GUEST] "
BOOT_LANES = ("bios-ahci", "bios-virtio", "uefi-ahci", "uefi-virtio")


def named_regular(path):
    if not stat.S_ISREG(path.lstat().st_mode) or path.resolve().is_relative_to("/dev"):
        raise RuntimeError(f"not a fresh regular fixture image: {path.name}")


def compile_probe(folder):
    elf = folder / GUEST
    run(*shlex.split(os.environ.get("CC", "cc")), "-m64", "-std=c11", "-O2", "-Wall", "-Wextra",
        "-Werror", "-ffreestanding", "-fno-pie", "-fno-stack-protector", "-mno-red-zone",
        "-static", "-nostdlib", "-no-pie", "-Wl,-z,noexecstack", "-Wl,--build-id=none",
        "-I", "abi/include", f"tools/{GUEST}.c", "-o", str(elf))
    run(sys.executable, "tools/check_userspace_elf.py", str(elf))
    return elf


def installed_options(version, system_version=2):
    options = ["--disk-root", "--installed-system-v1"]
    for role, value in (("Data", version), ("System", system_version)):
        if value == 3:
            options.extend([f"--{role.lower()}-fs-version", "3"])
        elif value != 2:
            raise ValueError(f"unsupported test {role} version {value}")
    # The installer selects v2 by omission for each partition.
    return options


def install_new(image, options):
    # The installer requires a nonexistent destination for the new mode.
    # Test callers only supply fixed names inside new private temp directories.
    if image.exists() or image.is_symlink() or image.resolve().is_relative_to("/dev"):
        raise RuntimeError("installation test needs a fresh private destination")
    run(sys.executable, "tools/install_disk.py", str(image), "--profile", "minimal", "--no-build",
        "--yes-i-know-this-erases-the-disk", *options)
    named_regular(image)
    return partition_ranges(image)


def copy_image(source, destination):
    named_regular(source)
    with destination.open("xb"):
        pass
    shutil.copyfile(source, destination)
    named_regular(destination)


def esp_volume(image, esp):
    return f"{image}@@{esp[0] * SECTOR_SIZE}"


def require_rescue_inventory(image, esp, directory):
    unpacked = directory / "rescue-initrd.img"
    run("mcopy", "-i", esp_volume(image, esp), FAT_INITRD, str(unpacked))
    entries = archive_entries(unpacked)
    # Rescue has a separate /app/dsh, not the installed service's path.
    # It deliberately carries no init, lifecycle manifest, installed probe,
    # or calc, so the positive guest cannot resolve them through the ESP.
    if set(entries) != {"/app/dsh", "/assets/exec-path"}:
        raise RuntimeError(f"unexpected rescue archive inventory: {sorted(entries)}")
    if not entries["/app/dsh"].startswith(b"\x7fELF") or entries["/assets/exec-path"] != b"/system/bin:/app\n":
        raise RuntimeError("rescue shell or path manifest differs from the accepted package")


def select_actual_rescue_entry(image, esp, directory):
    config = directory / "limine.conf"
    volume = esp_volume(image, esp)
    run("mcopy", "-i", volume, FAT_CONFIG, str(config))
    text = config.read_text(encoding="utf-8")
    normal = "/Dunit Minimal - Installed\n"
    rescue = "/Dunit Minimal - Archive Recovery\n"
    header, normal_sep, tail = text.partition(normal)
    installed_stanza, rescue_sep, rescue_stanza = tail.partition(rescue)
    if (not normal_sep or not rescue_sep or "dunit.root=session-v1" not in installed_stanza
            or "dunit.root=recovery" not in rescue_stanza):
        raise RuntimeError("expected packaged installed-session and explicit rescue stanzas")
    # Do not synthesize the kernel command line or append replacement modules.
    config.write_text(header + rescue_sep + rescue_stanza, encoding="utf-8")
    run("mcopy", "-o", "-i", volume, str(config), FAT_CONFIG)


def calc_actions():
    return [{"wait_marker": "calc> ", "timeout": 25},
            {"type_text": "410+3"}, {"wait_marker": "[STDOUT] 413", "timeout": 25},
            {"type_text": "700+1"}, {"wait_marker": "[STDOUT] 701", "timeout": 25},
            {"type_text": "exit"}, {"wait_marker": "calc: bye", "timeout": 25}]


def wait_for(text):
    return [{"wait_marker": text, "timeout": 40}]


def boot(logdir, image, accel, lane, *, mode, provisioning=None, reset=False, reason=None,
         v3_asset=False):
    logdir.mkdir()
    named_regular(image)
    firmware, bus = lane.split("-")
    actions = {}
    required = [TERMINAL_READY, f"[BOOT] firmware={firmware.upper()}", "[BOOT] initrd payload OK",
                "[BOOT] installer payload unavailable", "[BOOT] BIOS payload unavailable"]
    forbidden = ["[PANIC]", "[USER-FAULT]", "[BOOT] installer payload OK", "[BOOT] BIOS payload OK",
                 GUEST_MARK + "FAIL"]
    actual_calc = False
    ready = TERMINAL_READY
    if mode in ("stock", "seed", "verify-reset", "verify"):
        ready = PROMPT
        required.extend([SESSION, INIT_BOOT, INIT + "start", INIT + "terminal manifest loaded",
                         INIT + "terminal spawned pid=", INIT + provisioning, PROMPT])
        forbidden.extend([RECOVERY, INSTALLED, "[DUNITFS] auto-mounted", "[INSTALLED-SESSION] stopped",
                          INIT + "provisioning failed", INIT + "terminal faulted", INIT + "terminal spawn failed",
                          INIT + "invalid terminal manifest", "dsh: command not found: calc"])
        if mode in ("stock", "seed"):
            # No path, exec alias, or additional argv: exercise the installed
            # userspace foreground shell's own PATH and keyboard handoff.
            actions["calc"] = calc_actions()
            actual_calc = True
        if v3_asset:
            actions[f"cat {V3_WITNESS_PATH}"] = wait_for(f"[STDOUT] {V3_WITNESS}")
            required.append(f"[STDOUT] {V3_WITNESS}")
        if mode != "stock":
            witness = {"seed": "seed complete", "verify-reset": "first read-back complete",
                       "verify": "second read-back complete"}[mode]
            actions[f"{GUEST} {mode}"] = wait_for(GUEST_MARK + witness)
            required.extend([GUEST_MARK + witness,
                             GUEST_MARK + "ordinary child denied raw/admin/display/input authority",
                             GUEST_MARK + "System write open, capability, and root create denied",
                             GUEST_MARK + "Data mount anchors refuse removal or rename",
                             GUEST_MARK + "exact config and two fsynced Data witnesses; aliases coherent",
                             GUEST_MARK + "both volatile witnesses absent"])
            if reset:
                required.append(GUEST_MARK + "distinct /run and /tmp witnesses present before host reset")
        else:
            # A following real shell builtin proves control returned to dsh
            # rather than accepting a stale prompt reprinted by line editing.
            actions["echo stock-session-returned"] = wait_for("[STDOUT] stock-session-returned")
            required.append("[STDOUT] stock-session-returned")
    elif mode == "rescue":
        if reason is None:
            raise ValueError("rescue case requires an exact recovery reason")
        required.append(RECOVERY + reason)
        forbidden.extend([SESSION, INIT_BOOT, INIT, "[DUNITFS] auto-mounted", "calc> ", GUEST_MARK,
                          "[ELF-TEST] userspace app started"])
        for path in (INIT_PATH, TERMINAL_PATH, CALC_PATH):
            marker = f"exec: {path} not found"
            actions[f"exec {path}"] = wait_for(marker)
            required.append(marker)
        actions["cat /assets/exec-path"] = wait_for("/system/bin:/app")
        required.append("/system/bin:/app")
    elif mode == "legacy":
        actions["exec /app/calc"] = calc_actions() + wait_for("[EXEC] /app/calc returned code=0")
        required.extend(["[EXEC] loading /app/calc", "[EXEC] /app/calc returned code=0"])
        forbidden.extend([SESSION, INIT_BOOT, INIT, RECOVERY, GUEST_MARK])
        actual_calc = True
    else:
        raise ValueError(f"unknown installed session scene: {mode}")
    if actual_calc:
        required.extend(["calc> ", "[STDOUT] 413", "[STDOUT] 701", "calc: bye"])
    spec = {"cmd": list(actions), "command_actions": actions}
    if reset:
        spec["host_reset"] = True
    markers = logdir / "markers.json"
    markers.write_text(json.dumps({
        "description": f"M5 installed-system-v1: {lane} {mode}", "run": spec,
        "required": required, "forbidden": forbidden,
    }, indent=2) + "\n", encoding="utf-8")
    report = subprocess.run([
        sys.executable, "tools/qemu_test.py", "--disk", str(image), "--disk-bus", bus,
        "--accel", accel, "--cpus", "4", "--qmp-transport", "stdio", "--markers-file", str(markers),
        "--workdir", str(logdir), "--ready-marker", ready, "--boot-timeout", "180", "--timeout", "310",
        "--cmd-timeout", "65", "--settle", "2", "--post-boot-delay", "3", "--json",
        *(["--uefi"] if firmware == "uefi" else []),
    ], cwd=ROOT, capture_output=True, text=True, timeout=340)
    (logdir / "result.json").write_text(report.stdout, encoding="utf-8")
    (logdir / "runner-stderr.log").write_text(report.stderr, encoding="utf-8")
    if report.returncode:
        raise RuntimeError(f"guest verification failed; see {logdir}")
    result = json.loads(report.stdout)
    if reset and result.get("host_reset") != "host-qmp-system-reset":
        raise RuntimeError("missing QMP proof of host-triggered reset")
    if actual_calc:
        calc = "calc" if mode != "legacy" else "exec /app/calc"
        output = next(item["serial_output"] for item in result["commands"] if item["command"] == calc)
        # Avoid substring-only success: neither input expression equals its
        # answer, and the answer must occupy its own stdout line.
        for number in (413, 701):
            if not re.search(rf"(?m)^\[STDOUT\] {number}\r?$", output):
                raise RuntimeError(f"calc did not print the exact foreground answer {number}")
    if v3_asset:
        output = next(item["serial_output"] for item in result["commands"]
                      if item["command"] == f"cat {V3_WITNESS_PATH}")
        if not re.search(rf"(?m)^\[STDOUT\] {re.escape(V3_WITNESS)}\r?$", output):
            raise RuntimeError("System v3 asset read did not return exact witness bytes")
    print(f"[SESSION-V1] {lane}: {logdir.name} passed", flush=True)


def system_overlay(image, part, session, overrides=None, probe=None, *, system_version=2):
    files = dict(session.system_files)
    executables = set(session.executables)
    for path, replacement in (overrides or {}).items():
        if path not in files:
            raise RuntimeError(f"cannot perturb absent System fixture path: {path}")
        if replacement is None:
            del files[path]
            executables.discard(path)
        else:
            files[path] = replacement
    if probe is not None:
        if GUEST_PATH in files:
            raise RuntimeError("test probe unexpectedly packaged as a production app")
        files[GUEST_PATH] = probe.read_bytes()
        executables.add(GUEST_PATH)
        if system_version == 3:
            # This layout cannot fit a v2 System table, even without the probe.
            for i in range(70):
                files[f"{V3_ASSETS}/asset-{i:03}.txt"] = f"immutable System v3 asset {i:03}\n".encode()
    format_dunitfs(image, *part, files, version=system_version,
                   directories=session.system_directories, executables=executables)


def require_system_version(image, part, version):
    named_regular(image)
    with image.open("rb") as disk:
        disk.seek(part[0] * SECTOR_SIZE)
        headers = [disk.read(SECTOR_SIZE), disk.read(SECTOR_SIZE)]
    if not headers[0].startswith(f"DUNITFS{version}".encode()) or headers[0] != headers[1]:
        raise RuntimeError("installer did not publish the requested mirrored System version")


def corrupt_system_mirror(image, part):
    """Change one checksum byte on a private copied fixture, never a device."""
    named_regular(image)
    with image.open("r+b", buffering=0) as disk:
        offset = (part[0] + 1) * SECTOR_SIZE + SECTOR_SIZE - 4
        disk.seek(offset)
        byte = disk.read(1)
        if len(byte) != 1:
            raise RuntimeError("fixture System backup header outside image")
        disk.seek(offset)
        if disk.write(bytes([byte[0] ^ 1])) != 1:
            raise RuntimeError("short fixture System backup checksum write")
        os.fsync(disk.fileno())


def unchanged(image, parts, expected_system, expected_data):
    if digest(image, parts[2]) != expected_system or digest(image, parts[3]) != expected_data:
        raise RuntimeError("installed/recovery verification changed a protected fixture partition")


def one_lane(dest, probe, accel, lane, version, system_version=2):
    from installed_system import load_installed_system

    dest.mkdir()
    with tempfile.TemporaryDirectory(prefix="private-", dir=dest) as private:
        folder = Path(private)
        stock = folder / "stock.img"
        parts = install_new(stock, installed_options(version, system_version))
        if set(parts) != {1, 2, 3}:
            raise RuntimeError("expected the actual ESP, System and Data partitions")
        require_system_version(stock, parts[2], system_version)
        session = load_installed_system(ROOT, parts[2][1] * SECTOR_SIZE)
        for path in (INIT_PATH, TERMINAL_PATH, CALC_PATH):
            if path not in session.executables:
                raise RuntimeError(f"missing production System executable: {path}")
        if session.system_files.get(LAYOUT_PATH) != LAYOUT or TERMINAL_MANIFEST not in session.system_files:
            raise RuntimeError("missing production System layout or service manifest")
        require_rescue_inventory(stock, parts[1], folder)
        stock_system = digest(stock, parts[2])
        blank_data = digest(stock, parts[3])
        with tempfile.TemporaryDirectory(prefix="overlay-", dir=folder) as temp:
            overlay = Path(temp) / "probe.img"
            copy_image(stock, overlay)
            system_overlay(overlay, parts[2], session, probe=probe, system_version=system_version)
            require_system_version(overlay, parts[2], system_version)
            v3_asset = system_version == 3
            system = digest(overlay, parts[2])
            unchanged(overlay, parts, system, blank_data)
            boot(dest / "seed-reset-1", overlay, accel, lane, mode="seed",
                 provisioning="provisioning complete", reset=True, v3_asset=v3_asset)
            durable_data = digest(overlay, parts[3])
            if durable_data == blank_data:
                raise RuntimeError("no fsynced witness reached Data")
            unchanged(overlay, parts, system, durable_data)
            boot(dest / "readback-reset-2", overlay, accel, lane, mode="verify-reset",
                 provisioning="provisioning already complete", reset=True, v3_asset=v3_asset)
            unchanged(overlay, parts, system, durable_data)
            boot(dest / "readback-2", overlay, accel, lane, mode="verify",
                 provisioning="provisioning already complete", v3_asset=v3_asset)
            unchanged(overlay, parts, system, durable_data)

        # Also prove stock production init/service/calc function without the
        # acceptance ELF or any System overlay at all.
        boot(dest / "stock", stock, accel, lane, mode="stock", provisioning="provisioning complete")
        stock_data = digest(stock, parts[3])
        unchanged(stock, parts, stock_system, stock_data)
        for name, changes, reason in (
            ("explicit-rescue", {}, "explicit-recovery"),
            ("bad-layout", {LAYOUT_PATH: b"DUNIT-LAYOUT-X\n"}, "system-layout"),
            ("missing-init", {INIT_PATH: None}, "session-init-file"),
            ("bad-init-elf", {INIT_PATH: b"invalid static init executable\n"}, "session-init-elf"),
        ):
            with tempfile.TemporaryDirectory(prefix=f"{name}-", dir=folder) as temp:
                case_dir = Path(temp)
                disk = case_dir / "fixture.img"
                copy_image(stock, disk)
                if changes:
                    system_overlay(disk, parts[2], session, overrides=changes, system_version=system_version)
                else:
                    select_actual_rescue_entry(disk, parts[1], case_dir)
                expected_system = digest(disk, parts[2])
                unchanged(disk, parts, expected_system, stock_data)
                boot(dest / name, disk, accel, lane, mode="rescue", reason=reason)
                unchanged(disk, parts, expected_system, stock_data)
        if system_version == 3:
            with tempfile.TemporaryDirectory(prefix="torn-system-", dir=folder) as temp:
                disk = Path(temp) / "fixture.img"
                copy_image(stock, disk)
                corrupt_system_mirror(disk, parts[2])
                expected_system = digest(disk, parts[2])
                unchanged(disk, parts, expected_system, stock_data)
                boot(dest / "torn-system", disk, accel, lane, mode="rescue", reason="system-filesystem")
                unchanged(disk, parts, expected_system, stock_data)
        legacy = folder / "legacy.img"
        legacy_parts = install_new(legacy, [])
        if set(legacy_parts) != {1, 2}:
            raise RuntimeError("old default Minimal disk layout changed")
        legacy_data = digest(legacy, legacy_parts[2])
        boot(dest / "legacy", legacy, accel, lane, mode="legacy")
        if digest(legacy, legacy_parts[2]) != legacy_data:
            raise RuntimeError("read-only legacy operation changed its Dunit partition")
    (dest / "summary.json").write_text(json.dumps({
        "lane": lane, "accel": accel, "system_fs_version": system_version,
        "data_fs_version": version, "verified_host_emulator_resets": 2,
        "probe_system_sha256_unchanged": system.hex(), "stock_system_sha256_unchanged": stock_system.hex(),
        "durable_data_sha256_both_readbacks": durable_data.hex(),
    }, indent=2) + "\n", encoding="utf-8")


def parse_args(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--workdir", type=Path, default=ROOT / "build/installed-session")
    parser.add_argument("--accel", choices=("tcg", "kvm"), default="tcg")
    lanes = parser.add_mutually_exclusive_group()
    lanes.add_argument("--lane", choices=BOOT_LANES, action="append",
                       help="repeat to select firmware/bus pairs (default: BIOS/AHCI)")
    lanes.add_argument("--matrix", action="store_true", help="run all four firmware/bus pairs")
    parser.add_argument("--system-fs-version", type=int, choices=(2, 3), default=2)
    parser.add_argument("--data-fs-version", type=int, choices=(2, 3), default=3)
    parser.add_argument("--compile-only", action="store_true", help="validate the probe without image or VM")
    args = parser.parse_args(argv)
    if args.lane and len(set(args.lane)) != len(args.lane):
        parser.error("do not repeat a lane")
    args.lanes = BOOT_LANES if args.matrix else tuple(args.lane or BOOT_LANES[:1])
    args.workdir = args.workdir.resolve()
    if args.workdir.is_relative_to("/dev"):
        parser.error("--workdir must not refer to a host device directory")
    return args


def main():
    args = parse_args()
    workdir = args.workdir
    workdir.mkdir(parents=True, exist_ok=True)
    logs = Path(tempfile.mkdtemp(prefix="run-", dir=workdir))
    print(f"[SESSION-V1] logs={logs}", flush=True)
    probe = compile_probe(logs)
    if not args.compile_only:
        for lane in args.lanes:
            one_lane(logs / lane, probe, args.accel, lane, args.data_fs_version, args.system_fs_version)


if __name__ == "__main__":
    main()
