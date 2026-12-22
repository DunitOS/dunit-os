#!/usr/bin/env python3
"""Resolve two bounded developer crash records against exact native PIE/DSO ELF build IDs."""

import argparse
from dataclasses import dataclass
import hashlib
import json
from pathlib import Path
import re
import struct
import subprocess
import tempfile

from check_userspace_elf import check as check_elf


APP = Path("app/dunit_crash_buildid")
DSO = Path("system/lib/libdunit_crash_buildid.so.1")
MAX_LOG = 4 << 20
MAX_ELF = 8 << 20
MAX_NOTE = 4096
MAX_ADDRESS = 1 << 47
NATIVE_INTERP = b"/system/lib/ld-musl-x86_64.so.1\0"
READY = "[TERM-007] Starting main loop"
START = f"[EXEC] loading /{APP}"
EXIT = f"[EXEC] /{APP} killed by invalid opcode"
CLEAN = "[PROCESS-RUN] VFS handles clean"
RECOVERY_START = "[EXEC] loading /app/exit_test"
RECOVERY_EXIT = "[EXEC] /app/exit_test returned code=7"
PROBE = re.compile(
    r"\[CRASH-ID-PROBE\] pid=([1-9][0-9]{0,9}) mode=(pie|dso) "
    r"pie=([0-9a-f]{40})@0x([0-9a-f]{1,12}) dso=([0-9a-f]{40})@0x([0-9a-f]{1,12})")
FAULT = re.compile(
    r"\[USER-FAULT\] pid=([1-9][0-9]{0,9}) reason=invalid-opcode "
    r"rip=0x([0-9a-f]{1,12}) rsp=0x[0-9a-f]{1,12} err=0x0")


@dataclass(frozen=True)
class ElfImage:
    build_id: str
    executable: tuple[tuple[int, int], ...]
    has_interpreter: bool

    def at(self, bias, pc):
        if not (0 < bias < MAX_ADDRESS and bias % 4096 == 0 and bias <= pc < MAX_ADDRESS):
            return None
        address = pc - bias
        return address if any(start <= address < end for start, end in self.executable) else None


def read_bounded(path, limit):
    if not path.is_file():
        raise ValueError(f"expected regular input file: {path.name}")
    with path.open("rb") as stream:
        data = stream.read(limit + 1)
    if len(data) > limit:
        raise ValueError(f"input exceeds bounded report limit: {path.name}")
    return data


def inspect_elf(data):
    check_elf(data, allow_dynamic=True)
    if struct.unpack_from("<H", data, 16)[0] != 3:
        raise ValueError("the crash witness requires ET_DYN PIE and DSO files")
    offset, = struct.unpack_from("<Q", data, 32)
    width, count = struct.unpack_from("<HH", data, 54)
    if count > 256:
        raise ValueError("too many ELF program headers")
    headers = [struct.unpack_from("<IIQQQQQQ", data, offset + i * width) for i in range(count)]
    interpreters = [data[off:off + size] for kind, _, off, _, _, size, _, _ in headers if kind == 3]
    if interpreters not in ([], [NATIVE_INTERP]):
        raise ValueError("the witness has a foreign or ambiguous interpreter")
    loads = [(flags, off, addr, filesz) for kind, flags, off, addr, _, filesz, _, _ in headers if kind == 1]
    regions = tuple(sorted((addr, addr + size) for flags, _, addr, size in loads if flags == 5 and size))
    if not regions or any(a[1] > b[0] for a, b in zip(regions, regions[1:])):
        raise ValueError("missing or ambiguous executable file-backed ranges")

    ids = []
    for kind, _, start, address, _, size, _, _ in headers:
        if kind != 4:  # PT_NOTE
            continue
        if size > MAX_NOTE or not any(flags & 4 and off <= start and addr <= address
                                      and start - off == address - addr and start - off + size <= filesz
                                      for flags, off, addr, filesz in loads):
            raise ValueError("build-ID notes must be bounded and file-backed by a readable load")
        pos, end = start, start + size
        while pos < end:
            if end - pos < 12:
                raise ValueError("truncated ELF note")
            namesz, descsz, note_type = struct.unpack_from("<III", data, pos)
            name = pos + 12
            desc = name + ((namesz + 3) & ~3)
            pos = desc + ((descsz + 3) & ~3)
            if pos > end:
                raise ValueError("ELF note extends past its segment")
            if note_type == 3 and namesz == 4 and data[name:name + namesz] == b"GNU\0":
                if descsz != 20:
                    raise ValueError("expected a 20-byte GNU build ID")
                ids.append(data[desc:desc + descsz].hex())
    if len(ids) != 1:
        raise ValueError("expected exactly one GNU build ID")
    return ElfImage(ids[0], regions, bool(interpreters))


def parse_log(data):
    ready = False
    active = False
    completed = set()
    collecting_clean = None
    recovery = False
    probe = fault = None
    cases = {}
    for raw in data.decode("utf-8", errors="replace").splitlines():
        if not ready:
            ready = not raw.startswith("[STDOUT] ") and raw.endswith(READY)
            continue
        if raw.startswith("[STDOUT] "):
            message = raw.removeprefix("[STDOUT] ")
            if message.startswith("[CRASH-ID-PROBE]"):
                if not active or probe is not None or not (probe := PROBE.fullmatch(message)):
                    raise ValueError("unscoped, duplicate or invalid module record")
            # An application's stdout cannot provide kernel fault or exit records.
            continue
        line = raw
        if line == START:
            if active or collecting_clean is not None or len(cases) == 2:
                raise ValueError("overlapping or excess crash witness runs")
            active = True
            probe = fault = None
        elif line.startswith("[USER-FAULT]"):
            if not active or fault is not None or not (fault := FAULT.fullmatch(line)):
                raise ValueError("unscoped, duplicate or unexpected user fault")
        elif line == EXIT:
            if not active or not probe or not fault or probe[1] != fault[1] or probe[2] in cases:
                raise ValueError("fault does not uniquely match a crash witness process")
            cases[probe[2]] = (probe[3], int(probe[4], 16), probe[5], int(probe[6], 16), int(fault[2], 16))
            collecting_clean = probe[2]
            active = False
        elif line == RECOVERY_START:
            if active or collecting_clean is not None or completed != {"pie", "dso"} or recovery:
                raise ValueError("unexpected recovery witness launch")
            recovery = True
        elif line == RECOVERY_EXIT:
            if not recovery or collecting_clean is not None or completed != {"pie", "dso"}:
                raise ValueError("recovery exit did not match its witness")
            collecting_clean = "recovery"
        elif line == CLEAN and collecting_clean is not None:
            completed.add(collecting_clean)
            collecting_clean = None
        elif line.startswith("[EXEC]") and (active or collecting_clean is not None
                                                or (recovery and "recovery" not in completed)):
            raise ValueError("unexpected child exit or concurrent foreground exec")
        elif line.startswith("[PANIC]") or line == "[PROCESS-RUN] VFS handles leaked":
            raise ValueError("kernel panic or leaked handles after readiness")
    if active or completed != {"pie", "dso", "recovery"}:
        raise ValueError("missing complete PIE, DSO or recovery witnesses")
    return cases


def resolve_cases(log, images):
    report = []
    for mode, (pie_id, pie_bias, dso_id, dso_bias, pc) in sorted(parse_log(log).items()):
        if (pie_id != images["pie"].build_id or dso_id != images["dso"].build_id or pie_id == dso_id
                or pie_bias == dso_bias or any(bias <= 0 or bias >= MAX_ADDRESS or bias % 4096
                                              for bias in (pie_bias, dso_bias))):
            raise ValueError("guest module identity or mapping disagrees with supplied artifacts")
        positions = {"pie": images["pie"].at(pie_bias, pc), "dso": images["dso"].at(dso_bias, pc)}
        if positions[mode] is None or any(addr is not None for view, addr in positions.items() if view != mode):
            raise ValueError("fault does not resolve uniquely in the expected file-backed module")
        report.append({"module": mode, "reason": "invalid-opcode", "elf_virtual_address": hex(positions[mode])})
    return report


def symbol_name(artifact, address):
    with tempfile.TemporaryDirectory(prefix="dunit-crash-symbol-") as directory:
        elf = Path(directory) / "image.elf"
        elf.write_bytes(artifact)
        run = subprocess.run(["addr2line", "-f", "-e", elf, address], check=True,
                             text=True, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, timeout=5)
    name = run.stdout.splitlines()[0] if run.stdout else ""
    return name if re.fullmatch(r"[a-zA-Z0-9_.$:]{1,128}", name) else None


def make_report(log, overlay):
    overlay = overlay.resolve(strict=True)
    paths = {"pie": APP, "dso": DSO}
    images = {}
    artifacts = {}
    for mode, relative in paths.items():
        path = (overlay / relative).resolve(strict=True)
        if not path.is_relative_to(overlay):
            raise ValueError("fixture ELF path escapes the supplied overlay")
        artifacts[mode] = read_bounded(path, MAX_ELF)
        images[mode] = inspect_elf(artifacts[mode])
    if not images["pie"].has_interpreter or images["dso"].has_interpreter:
        raise ValueError("expected the native PIE and a DSO without an interpreter")
    faults = resolve_cases(log, images)
    for fault in faults:
        mode = fault["module"]
        fault["symbol"] = symbol_name(artifacts[mode], fault["elf_virtual_address"])
        if fault["symbol"] != f"dunit_crash_{mode}_point":
            raise ValueError("fault does not resolve to the checked-in witness symbol")
    return {"schema_version": 1,
            "modules": {mode: {"guest_path": "/" + str(path), "build_id": images[mode].build_id,
                               "sha256": hashlib.sha256(artifacts[mode]).hexdigest()}
                        for mode, path in paths.items()},
            "faults": faults, "recovery": {"guest_path": "/app/exit_test", "exit_code": 7}}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--serial-log", type=Path, required=True)
    parser.add_argument("--overlay", type=Path, required=True, help="exact compiled witness ELF files")
    args = parser.parse_args()
    try:
        log = read_bounded(args.serial_log, MAX_LOG)
        print(json.dumps(make_report(log, args.overlay), indent=2, sort_keys=True))
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
