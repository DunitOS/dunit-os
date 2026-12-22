#!/usr/bin/env python3
"""Inventory native dynamic executables in a hash-pinned Dunit release ISO."""

import argparse
import hashlib
import json
from pathlib import Path
import struct
import sys

from check_image_profile import ET_DYN, LIBC_SO, MUSL_INTERPRETER, PT_DYNAMIC, PT_INTERP
from check_userspace_elf import check as check_elf
from release_archive import DEFAULT_ARCHIVE, load_release_archive


ET_EXEC = 2
EM_X86_64 = 62
EHDR = struct.Struct("<HHIQQQIHHHHHH")
PHDR = struct.Struct("<IIQQQQQQ")


def executable_interpreter(data: bytes, kind: int, entry: int, offset: int,
                           size: int, count: int) -> str | None:
    if kind not in (ET_EXEC, ET_DYN):
        return None
    if (size != PHDR.size or not 0 < count < 0xffff or offset < 16 + EHDR.size
            or offset + size * count > len(data)):
        raise ValueError("invalid program-header table")
    interpreter = None
    dynamic_tables = 0
    for index in range(count):
        segment, _, start, _, _, length, _, _ = PHDR.unpack_from(data, offset + index * size)
        if segment == PT_DYNAMIC:
            dynamic_tables += 1
        if segment != PT_INTERP:
            continue
        if interpreter is not None or not 3 <= length <= 4096 or start + length > len(data):
            raise ValueError("invalid or duplicate PT_INTERP segment")
        raw = data[start:start + length]
        if raw[-1] != 0 or b"\x00" in raw[:-1] or not raw.startswith(b"/"):
            raise ValueError("PT_INTERP must be a NUL-terminated absolute path")
        interpreter = raw[:-1].decode("utf-8")
    if interpreter == MUSL_INTERPRETER:
        if not entry or dynamic_tables != 1:
            raise ValueError("native PT_INTERP needs an entry point and one PT_DYNAMIC")
        check_elf(data, allow_dynamic=True)
    return interpreter


def inventory(entries: dict[str, bytes]) -> dict:
    native = []
    foreign = []
    other_elf = []
    elf_count = 0
    for path, data in sorted(entries.items()):
        if not data.startswith(b"\x7fELF"):
            continue
        elf_count += 1
        try:
            if len(data) < 16:
                raise ValueError("truncated ELF identification")
            if data[4:6] != b"\x02\x01":
                if data[4] not in (1, 2) or data[5] not in (1, 2):
                    raise ValueError("invalid ELF class or byte order")
                other_elf.append(path)
                continue
            if len(data) < 16 + EHDR.size:
                raise ValueError("truncated ELF header")
            kind, machine, version, entry, offset, _, _, ehsize, phsize, phnum, *_ = (
                EHDR.unpack_from(data, 16)
            )
            if data[6] != 1 or version != 1 or ehsize != 16 + EHDR.size:
                raise ValueError("invalid ELF version or header size")
            if machine != EM_X86_64:
                other_elf.append(path)
                continue
            interpreter = executable_interpreter(data, kind, entry, offset, phsize, phnum)
            if interpreter is not None:
                item = {"path": path, "type": "ET_EXEC" if kind == ET_EXEC else "ET_DYN",
                        "interpreter": interpreter, "bytes": len(data),
                        "sha256": hashlib.sha256(data).hexdigest()}
                (native if interpreter == MUSL_INTERPRETER else foreign).append(item)
        except (ValueError, struct.error) as error:
            raise ValueError(f"{path}: {error}") from error
    return {"archive_entries": len(entries), "elf_entries": elf_count,
            "native_pt_interp": native, "foreign_pt_interp": foreign,
            "other_elf_paths": other_elf,
            "native_runtime_files": {path: path in entries
                                     for path in (LIBC_SO, MUSL_INTERPRETER)}}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("release_iso", type=Path)
    parser.add_argument("--sha256", required=True, help="published release ISO SHA-256")
    parser.add_argument("--archive", default=DEFAULT_ARCHIVE, help="initrd path in the ISO")
    parser.add_argument("--require-native", action="store_true",
                        help="fail if no native PT_INTERP executable is present")
    args = parser.parse_args()
    try:
        entries, digest = load_release_archive(args.release_iso.resolve(), args.sha256, args.archive)
        report = inventory(entries)
    except (OSError, ValueError) as error:
        print(f"[RELEASE-ELF] {error}", file=sys.stderr)
        return 2
    print(json.dumps({"iso_sha256": args.sha256.lower(), "archive": args.archive,
                      "archive_sha256": digest, **report}, indent=2))
    if args.require_native and not report["native_pt_interp"]:
        print("[RELEASE-ELF] no native PT_INTERP executable present", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
