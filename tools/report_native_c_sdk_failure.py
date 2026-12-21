#!/usr/bin/env python3
"""Offline provenance for the required Native C SDK gate. Never runs the guest."""
from __future__ import annotations

import hashlib
import json
from pathlib import Path
import re
import struct
import subprocess
import tempfile

from check_image_profile import read_archive
from check_userspace_elf import check as check_elf

TCC = "/system/bin/tcc"
BUILD = Path("build")
WORKDIR = BUILD / "native-c-sdk-ci"
SIGILL = re.compile(
    r"\[USER-FAULT\] pid=[1-9][0-9]{0,9} reason=invalid-opcode "
    r"rip=0x([0-9a-f]{1,12}) rsp=0x[0-9a-f]{1,12} err=0x0"
)


def tcc_sigill(lines) -> int | None:
    """Use only a unique fault in the explicitly loaded and killed TCC child."""
    active = False
    faults = []
    matches = []
    for line in (line.rstrip("\r\n") for line in lines):
        if line.startswith("[EXEC] loading "):
            active = line == f"[EXEC] loading {TCC}"
            faults.clear()
        elif active and line.startswith("[USER-FAULT]"):
            faults.append(SIGILL.fullmatch(line))
        elif active and line.startswith("[EXEC]"):
            if line == f"[EXEC] {TCC} killed by invalid opcode":
                match = faults[0] if len(faults) == 1 else None
                matches.append(int(match[1], 16) if match else None)
            active = False
    return matches[0] if len(matches) == 1 else None


def qemu_mode(lines) -> str | None:
    """Do not echo the full launcher command or its paths."""
    launches = [line.split() for line in lines if line.startswith("[qemu_test] launch: ")]
    if len(launches) != 1:
        return None

    def option(flag: str, default: str = "") -> str:
        tokens = launches[0]
        if flag not in tokens:
            return default
        if tokens.count(flag) != 1 or tokens[-1] == flag:
            return ""
        return tokens[tokens.index(flag) + 1]

    if option("-cdrom") != str((BUILD / "microkernel.iso").resolve()):
        return None
    machine = re.fullmatch(r"q35,accel=(tcg|kvm)", option("-machine"))
    cpu = option("-cpu", "default")
    if machine is None or re.fullmatch("[a-zA-Z0-9_.+-]{1,48}", cpu) is None:
        return None
    return f"machine=q35 accel={machine[1]} cpu={cpu}"


def executable_window(elf: bytes, pc: int) -> bytes | None:
    """Only decode file-backed execution bytes, never padding or writable data."""
    check_elf(elf)
    phoff, = struct.unpack_from("<Q", elf, 32)
    phentsize, phnum = struct.unpack_from("<HH", elf, 54)
    for index in range(phnum):
        kind, flags, offset, address, _, filesz = struct.unpack_from("<IIQQQQ", elf, phoff + index * phentsize)
        if kind == 1 and (flags & 1) and address <= pc < address + filesz:
            start = offset + pc - address
            return elf[start:min(start + 16, offset + filesz)]
    return None


def probe(args: list[str], cwd: Path | None = None) -> str:
    try:
        completed = subprocess.run(args, cwd=cwd, check=True, capture_output=True,
                                   text=True, errors="replace", timeout=10)
        return completed.stdout
    except (OSError, subprocess.SubprocessError):
        return ""


def log_value(path: Path, select) -> str | int | None:
    try:
        with path.open(encoding="utf-8", errors="replace") as data:
            return select(data)
    except OSError:
        return None


def packaged_tcc(iso: Path, scratch: Path) -> bytes:
    archive = scratch / "root-archive.bin"
    subprocess.run(["xorriso", "-osirrox", "on", "-indev", str(iso),
                    "-extract", "/boot/root-archive.bin", str(archive)],
                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=True, timeout=30)
    files = read_archive(archive.read_bytes())
    profile = json.loads(files["/system/share/dunit-image.json"])
    if not isinstance(profile, dict) or profile.get("name") != "full":
        raise ValueError("not a Full developer image")
    return files[TCC]


def main() -> None:
    for label, args in (
        ("GCC target", ["gcc", "-dumpmachine"]), ("GCC version", ["gcc", "--version"]),
        ("Linker", ["ld", "--version"]), ("QEMU", ["qemu-system-x86_64", "--version"]),
    ):
        lines = probe(args).splitlines()
        print(f"{label}: {lines[0][:160] if lines else 'unavailable'}")
    mode = log_value(WORKDIR / "harness.log", qemu_mode)
    if mode is None:
        print("No matching SDK ISO launch recorded; skipping the packaged compiler.")
        return
    print(f"Launch: {mode}")
    pc = log_value(WORKDIR / "qemu-serial.full.log", tcc_sigill)
    if pc is None:
        print("No unique TCC invalid-opcode record; skipping instruction context.")

    with tempfile.TemporaryDirectory(prefix="native-c-sdk-") as directory:
        scratch = Path(directory)
        try:
            elf = packaged_tcc(BUILD / "microkernel.iso", scratch)
            check_elf(elf)
        except (OSError, subprocess.SubprocessError, KeyError, ValueError):
            print("No validated packaged TCC ELF available in the Full developer ISO.")
            return
        print(f"Packaged TCC: {len(elf)} bytes sha256={hashlib.sha256(elf).hexdigest()}")
        (scratch / "dunit-tcc.elf").write_bytes(elf)
        notes = probe(["readelf", "-h", "-n", "dunit-tcc.elf"], cwd=scratch)
        fields = [line.strip() for line in notes.splitlines()
                  if line.strip().startswith(("Class:", "Machine:", "Type:", "Build ID:"))]
        for field in fields[:4]:
            print(field[:160])
        if not any(field.startswith("Build ID:") for field in fields[:4]):
            print("Build ID: unavailable")
        if pc is None:
            return
        window = executable_window(elf, pc)
        if window is None:
            print("Reported TCC instruction pointer is outside its file-backed executable ranges.")
            return
        print(f"TCC invalid-opcode instruction context at {pc:#x} (at most 16 bytes):")
        (scratch / "pc-window.bin").write_bytes(window)
        disassembly = probe(["objdump", "-D", "-b", "binary", "-m", "i386:x86-64",
                             f"--adjust-vma={pc:#x}", "pc-window.bin"], cwd=scratch)
        instructions = [line[:160] for line in disassembly.splitlines() if re.match(r"^\s*[0-9a-f]+:", line)]
        print("\n".join(instructions[:16]) or "Instruction bytes unavailable.")


if __name__ == "__main__":
    main()
