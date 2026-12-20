#!/usr/bin/env python3
"""Qualify the pinned musl dynamic fixture on an installed read-only System.

Build the regular installed-system-v1 Minimal inputs, then run `make installed-native-c`.
The main case boots the untouched installer-produced --installed-native-c-v1
System and independent rescue archive. Separate private test copies add an
unshipped status supervisor and omit only the selected artifact for negatives.
Use --validate-artifacts to check provenance, ELF contracts and the static checker
without an image or QEMU. This is native C coverage, not a platform release claim.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile

from check_userspace_elf import check
from install_disk import SECTOR_SIZE, format_dunitfs
from test_installed_disk_root import INSTALLED, RECOVERY, digest, run
from test_installed_session import (
    INIT, INIT_BOOT, PROMPT, SESSION, TERMINAL_READY, calc_actions, copy_image, install_new,
    installed_options, named_regular, require_rescue_inventory, wait_for,
)


ROOT = Path(__file__).resolve().parents[1]
MUSL = Path("toolchains/dunit-musl")
ARTIFACTS = Path("build/installed-native-c")
SYSROOT = Path("build/installed-native-c-sysroot")
LANES = ("bios-ahci", "bios-virtio", "uefi-ahci", "uefi-virtio")
SYS_LIB = "/system/lib/"
BIN = "/apps/native-c/bin/"
PIE = "musl_ldso"
EXEC = "musl_ldso_nopie"
LOADER = "ld-musl-x86_64.so.1"
DEP = "libdunit_test_dep.so"
PLUGIN = "libdunit_test_plugin.so"
PAYLOADS = {BIN + PIE: PIE, BIN + EXEC: EXEC, **{SYS_LIB + name: name for name in (LOADER, "libc.so", DEP, PLUGIN)}}
CHECKER = "dunit_system_ldso_check"
CHECKER_PATH = "/system/bin/" + CHECKER
MARK = "[SYSTEM-LDSO] "
RELRO_READ = MARK + "RELRO child read its relocated slot"
CHECK_MARK = "[SYSTEM-LDSO-CHECK] "
OK = CHECK_MARK + "installed dynamic child exit=0"
MISSING_NEEDED = CHECK_MARK + "missing-needed child exit=127"
MISSING_INTERP = CHECK_MARK + "missing-interp spawn EIO; no child"
CASES = {"run": (None, OK), "missing-needed": (SYS_LIB + DEP, MISSING_NEEDED),
         "missing-interp": (SYS_LIB + LOADER, MISSING_INTERP)}


def pin():
    tree = subprocess.check_output(["git", "ls-tree", "HEAD", "--", str(MUSL)], cwd=ROOT, text=True).split()
    if len(tree) != 4 or tree[:2] != ["160000", "commit"]:
        raise RuntimeError("could not find the pinned dunit-musl gitlink")
    revision = tree[2]
    actual = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT / MUSL, text=True).strip()
    dirty = subprocess.check_output(["git", "status", "--porcelain"], cwd=ROOT / MUSL, text=True).strip()
    if actual != revision or dirty:
        raise RuntimeError(f"check out clean pinned dunit-musl {revision} before running")
    return revision


def elf_table(path):
    check(path.read_bytes(), allow_dynamic=True)
    env = {**os.environ, "LC_ALL": "C"}
    return subprocess.check_output(["readelf", "-W", "-h", "-l", "-d", "-r", str(path)], text=True, env=env)


def require(description, condition):
    if not condition:
        raise RuntimeError(f"installed-native-c artifact: {description}")


def dynamic_artifacts():
    revision = pin()
    expected_names = set(PAYLOADS.values())
    folder = ROOT / ARTIFACTS
    evidence = json.loads((folder / "artifacts.json").read_text(encoding="utf-8"))
    require("manifest target/pin mismatch", evidence.get("target") == "x86_64-dunit"
            and evidence.get("musl_commit") == revision)
    require("manifest does not name exactly the six fixture artifacts",
            set(evidence.get("artifacts", {})) == expected_names)
    files = {}
    for name in sorted(expected_names):
        path = folder / name
        require(f"missing regular {name}", path.is_file() and not path.is_symlink())
        with path.open("rb") as stream:
            data = stream.read(8 * 1024 * 1024 + 1)
        require(f"empty or oversized {name}", 0 < len(data) <= 8 * 1024 * 1024)
        require(f"stale or foreign {name}", evidence["artifacts"][name] == {
            "bytes": len(data), "sha256": hashlib.sha256(data).hexdigest(),
        })
        files[name] = data
    require("runtime libc and loader bytes differ", files["libc.so"] == files[LOADER])
    for name in ("libc.so", LOADER):
        require(f"{name} does not match the pinned build sysroot", files[name] == (ROOT / SYSROOT / "lib" / name).read_bytes())
    for name in sorted(expected_names):
        metadata = elf_table(folder / name)
        executable = name in (PIE, EXEC)
        require(f"wrong ELF type for {name}", re.search(rf"(?m)^\s+Type:\s+{'EXEC' if name == EXEC else 'DYN'}\b", metadata))
        interps = re.findall(r"\[Requesting program interpreter: ([^\]]+)\]", metadata)
        require(f"wrong PT_INTERP for {name}", interps == ([SYS_LIB + LOADER] if executable else []))
        needed = set(re.findall(r"(?m)\(NEEDED\).*?\[([^\]]+)\]", metadata))
        if name in (PIE, EXEC, PLUGIN):
            require(f"{name} lacks the real DT_NEEDED edge to {DEP}", DEP in needed)
        if executable:
            require(f"{name} lacks explicit /system/lib RUNPATH", re.findall(
                r"(?m)\((?:RUNPATH|RPATH)\).*?\[([^\]]+)\]", metadata) == [SYS_LIB.rstrip("/")])
        if name in (PIE, EXEC, DEP, PLUGIN):
            require(f"{name} lacks GNU_RELRO", re.search(r"(?m)^\s+GNU_RELRO\s", metadata))
        if name in (DEP, PLUGIN):
            require(f"{name} lacks PT_TLS", re.search(r"(?m)^\s+TLS\s", metadata))
        if name == PIE:
            for relocation in ("R_X86_64_RELATIVE", "R_X86_64_GLOB_DAT", "R_X86_64_JUMP_SLOT"):
                require(f"{name} lacks {relocation}", relocation in metadata)
        if name == EXEC:
            require(f"{name} lacks R_X86_64_COPY", "R_X86_64_COPY" in metadata)
    return {path: files[name] for path, name in PAYLOADS.items()}, evidence


def compile_checker(folder):
    compiler = ROOT / SYSROOT / "bin/dunit-cc"
    if not compiler.is_file():
        raise RuntimeError("the pinned installed-native-c compiler is not built")
    program = folder / CHECKER
    run(str(compiler), "-O2", "-Wall", "-Wextra", "-Werror", "-o", str(program),
        "userspace/ctests/dunit_system_ldso_check.c")
    check(program.read_bytes())
    return program.read_bytes()


def check_addon_plan(base, enabled, dynamic):
    require("the installed add-on overlaps stock Minimal payload", not base.system_files.keys() & dynamic.keys())
    require("installed add-on file map differs from the six verified artifacts",
            enabled.system_files == {**base.system_files, **dynamic})
    require("installed add-on changed System executable modes",
            enabled.executables == base.executables | {BIN + PIE, BIN + EXEC, SYS_LIB + LOADER})
    require("installed add-on changed Data, rescue or base mount directories",
            enabled.data_directories == base.data_directories and enabled.rescue_archive == base.rescue_archive
            and enabled.system_directories == base.system_directories)


def overlay_runtime(image, system, stock, checker, missing):
    files = dict(stock.system_files)
    if CHECKER_PATH in files:
        raise RuntimeError("test-only runtime checker already present in production System")
    files[CHECKER_PATH] = checker
    if missing is not None:
        del files[missing]
    format_dunitfs(image, *system, files, directories=stock.system_directories,
                   executables=stock.executables | {CHECKER_PATH})


def relro_fault_status(serial, missing):
    tag = "[USER-FAULT]"
    count = serial.count(tag)
    # Native stdio and the dsh PTY relay can announce the same child twice.
    # An actual kernel tag still must occur exactly once for exactly one child.
    children = set(re.findall(re.escape(MARK) + r"expected RELRO fault child pid=(\d+)", serial))
    if missing:
        require("missing-library run faulted instead of returning a loader error", not count and not children)
        return
    require("expected exactly one observed RELRO child write-protection fault", len(children) == count == 1)
    # The exact read witness can race with the serial kernel record at RIP.
    # Account for that one known splice, without joining any unrelated lines.
    relay = re.escape("[STDOUT] " + RELRO_READ)
    hex_value = r"[0-9a-fA-F]+"
    fault = re.search(
        rf"(?m)^{re.escape(tag)} pid=(\d+) reason=page-fault rip=0x(?:{relay}\r?\n)?{hex_value}"
        rf" rsp=0x{hex_value} addr=0x{hex_value} err=0x({hex_value})\r?$", serial,
    )
    require("fault not the reported child or not a user write to a present page", fault is not None
            and fault[1] in children and int(fault[2], 16) & 7 == 7)


def missing_needed_status(serial):
    # The kernel records each musl write on STDERR. dsh can interleave its
    # PTY relay on STDOUT, but only STDERR establishes the diagnostic.
    stderr, stdout = "[STDERR] ", "[STDOUT] "
    failure = f"Error loading shared library {DEP}: No such file or directory"
    target = BIN + PIE
    needed = failure + " (needed by "
    expected = needed + target + ")"
    lines = serial.splitlines()
    reports = [index for index, line in enumerate(lines) if line.startswith(stderr + "Error loading shared library ")]
    error = f"expected exactly one complete STDERR loader error for {DEP} needed by {target}"
    if len(reports) != 1:
        raise RuntimeError(error)
    diagnostic = echo = ""
    for index in range(reports[0], len(lines)):
        line = lines[index]
        if line.startswith(stderr):
            diagnostic += line[len(stderr):]
            if diagnostic == expected:
                break
            if diagnostic not in (failure, needed) or line == stderr:
                raise RuntimeError(error)
        elif line.startswith(stdout) and line != stdout:
            echo += line[len(stdout):]
            if not diagnostic.startswith(echo):
                raise RuntimeError(error)
        else:
            raise RuntimeError(error)
    else:
        raise RuntimeError(error)
    if not any(line in (MISSING_NEEDED, stdout + MISSING_NEEDED) for line in lines[index + 1:]):
        raise RuntimeError("expected the supervisor's exact child exit=127 marker after the loader error")


def boot_case(logdir, image, accel, lane, mode):
    named_regular(image)
    logdir.mkdir()
    firmware, bus = lane.split("-")
    production = mode == "stock"
    negative = mode in ("missing-needed", "missing-interp")
    if production:
        command = f"{BIN + PIE} --system"
        witness = "[LDSO] all checks PASS"
    else:
        _, witness = CASES[mode]
        command = f"{CHECKER} {mode}"
    actions = {command: wait_for(witness), "calc": calc_actions()}
    required = [TERMINAL_READY, f"[BOOT] firmware={firmware.upper()}", "[BOOT] initrd payload OK", SESSION,
                INIT_BOOT, INIT + "terminal manifest loaded", INIT + "terminal spawned pid=", PROMPT,
                INIT + ("provisioning complete" if production else "provisioning already complete"),
                witness, "calc> ", "[STDOUT] 413", "[STDOUT] 701", "calc: bye"]
    if production:
        absent = f"dsh: command not found: {CHECKER_PATH}"
        actions[CHECKER_PATH] = wait_for(absent)
        required.append(absent)
    else:
        required.append(CHECK_MARK + "installed payload files present and readonly")
    forbidden = [RECOVERY, INSTALLED, "[PANIC]", CHECK_MARK + "FAIL", "[LDSO] FAIL", "[DISK-LDSO]",
                 INIT + "terminal faulted", INIT + "terminal spawn failed", INIT + "provisioning failed",
                 "dsh: command not found: calc"]
    if production:
        forbidden.append(CHECK_MARK)
    else:
        forbidden.append(f"dsh: command not found: {CHECKER}")
    if negative:
        forbidden.extend([OK, MARK + "loaded ", "[LDSO] all checks PASS", "[USER-FAULT]"])
        if mode == "missing-needed":
            required.append(CHECK_MARK + "confirmed missing DT_NEEDED file " + SYS_LIB + DEP)
            forbidden.append(MISSING_INTERP)
        else:
            required.append(CHECK_MARK + "confirmed missing PT_INTERP file " + SYS_LIB + LOADER)
            forbidden.extend([MISSING_NEEDED, "Error loading shared library"])
    else:
        required.extend([*(MARK + "loaded " + SYS_LIB + name for name in (LOADER, DEP, PLUGIN)),
                         MARK + "dynamic PIE + DT_NEEDED + getrandom PASS",
                         "[LDSO] multi-thread dynamic TLS (DTV) PASS",
                         "[LDSO] dlopen + dlsym + transitive DT_NEEDED + dlclose PASS",
                         "[LDSO] .fini_array order PASS", "[LDSO] ET_EXEC PT_INTERP + R_X86_64_COPY PASS",
                         RELRO_READ,
                         "[LDSO] PT_GNU_RELRO read-only enforcement PASS", "[LDSO] all checks PASS"])
        forbidden.extend([MISSING_NEEDED, MISSING_INTERP, "Error loading shared library"])
    manifest = logdir / "markers.json"
    manifest.write_text(json.dumps({
        "description": f"M5/P2 installed System dynamic C: {lane} {mode}",
        "run": {"cmd": list(actions), "command_actions": actions},
        "required": required, "forbidden": forbidden,
    }, indent=2) + "\n", encoding="utf-8")
    report = subprocess.run([
        sys.executable, "tools/qemu_test.py", "--disk", str(image), "--disk-bus", bus,
        "--accel", accel, "--cpus", "4", "--qmp-transport", "stdio", "--markers-file", str(manifest),
        "--workdir", str(logdir), "--ready-marker", PROMPT, "--boot-timeout", "180", "--timeout", "350",
        "--cmd-timeout", "90", "--settle", "2", "--post-boot-delay", "3", "--json",
        *(["--uefi"] if firmware == "uefi" else []),
    ], cwd=ROOT, capture_output=True, text=True, timeout=380)
    (logdir / "result.json").write_text(report.stdout, encoding="utf-8")
    (logdir / "runner-stderr.log").write_text(report.stderr, encoding="utf-8")
    if report.returncode:
        raise RuntimeError(f"dynamic System guest verification failed; see {logdir}")
    result = json.loads(report.stdout)
    output = next(item["serial_output"] for item in result["commands"] if item["command"] == "calc")
    for number in (413, 701):
        if not re.search(rf"(?m)^\[STDOUT\] {number}\r?$", output):
            raise RuntimeError(f"stock static calc did not print exact result {number} after the loader test")
    serial = (logdir / "qemu-serial.full.log").read_text(encoding="utf-8")
    relro_fault_status(serial, negative)
    if mode == "missing-needed":
        missing_needed_status(serial)
    print(f"[SYSTEM-LDSO] {lane}: {logdir.name} passed", flush=True)


def lane_run(logdir, lane, accel, data_version, dynamic, checker):
    from installed_system import load_installed_system

    logdir.mkdir()
    evidence = {}
    with tempfile.TemporaryDirectory(prefix="image-", dir=logdir) as folder_name:
        folder = Path(folder_name)
        stock = folder / "stock.img"
        parts = install_new(stock, [*installed_options(data_version), "--installed-native-c-v1"])
        if set(parts) != {1, 2, 3}:
            raise RuntimeError("expected ESP, System and Data")
        require_rescue_inventory(stock, parts[1], folder)
        system_bytes = parts[2][1] * SECTOR_SIZE
        base = load_installed_system(ROOT, system_bytes)
        spec = load_installed_system(ROOT, system_bytes, native_c_v1=True)
        check_addon_plan(base, spec, dynamic)
        stock_esp, stock_system = (digest(stock, parts[part]) for part in (1, 2))
        boot_case(logdir / "stock", stock, accel, lane, "stock")
        if digest(stock, parts[1]) != stock_esp or digest(stock, parts[2]) != stock_system:
            raise RuntimeError("dynamic guest changed the untouched production System or rescue ESP")
        stock_data = digest(stock, parts[3])
        evidence["stock"] = {"system_sha256": stock_system.hex(), "rescue_esp_sha256": stock_esp.hex()}
        for name, (omitted, _) in CASES.items():
            with tempfile.TemporaryDirectory(prefix=f"{name}-", dir=folder) as case_name:
                image = Path(case_name) / "fixture.img"
                copy_image(stock, image)
                overlay_runtime(image, parts[2], spec, checker, omitted)
                if digest(image, parts[1]) != stock_esp or digest(image, parts[3]) != stock_data:
                    raise RuntimeError("runtime fixture unexpectedly changed ESP or Data")
                system = digest(image, parts[2])
                boot_case(logdir / name, image, accel, lane, name)
                if (digest(image, parts[1]) != stock_esp or digest(image, parts[2]) != system
                        or digest(image, parts[3]) != stock_data):
                    raise RuntimeError("verify-only dynamic run changed System, Data or rescue ESP")
                evidence[name] = {"system_sha256": system.hex(), "rescue_esp_sha256": stock_esp.hex(),
                                  "previously_provisioned_data_sha256": stock_data.hex()}
    (logdir / "summary.json").write_text(json.dumps(evidence, indent=2) + "\n", encoding="utf-8")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--validate-artifacts", action="store_true", help="do not install or boot any image")
    parser.add_argument("--workdir", type=Path, default=ROOT / "build/installed-system-ldso")
    parser.add_argument("--accel", choices=("tcg", "kvm"), default="tcg")
    parser.add_argument("--data-fs-version", type=int, choices=(2, 3), default=3)
    lanes = parser.add_mutually_exclusive_group()
    lanes.add_argument("--lane", choices=LANES, action="append", help="repeat to select lanes (default: BIOS/AHCI)")
    lanes.add_argument("--matrix", action="store_true", help="qualify all four firmware/bus pairs")
    args = parser.parse_args()
    if args.lane and len(set(args.lane)) != len(args.lane):
        parser.error("do not repeat a lane")
    workdir = args.workdir.resolve()
    if workdir.is_relative_to("/dev"):
        parser.error("--workdir must not refer to a host device directory")
    workdir.mkdir(parents=True, exist_ok=True)
    logs = Path(tempfile.mkdtemp(prefix="run-", dir=workdir))
    print(f"[SYSTEM-LDSO] logs={logs}", flush=True)
    files, evidence = dynamic_artifacts()
    checker = compile_checker(logs)
    (logs / "artifacts.json").write_text(json.dumps(evidence, indent=2) + "\n", encoding="utf-8")
    print(f"[SYSTEM-LDSO] validated native ELF fixtures and pinned dunit-musl {evidence['musl_commit']}", flush=True)
    if not args.validate_artifacts:
        for lane in LANES if args.matrix else args.lane or LANES[:1]:
            lane_run(logs / lane, lane, args.accel, args.data_fs_version, files, checker)


if __name__ == "__main__":
    main()
