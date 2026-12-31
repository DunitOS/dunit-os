#!/usr/bin/env python3
"""Validate the static ELF profile accepted by Dunit Userspace ABI v0.

This is a release/build check, not a substitute for the kernel ELF validator.
No host executable or target code is executed by this module.
"""
import argparse
from pathlib import Path
import struct
import sys


class InvalidElf(ValueError):
    pass


# Only architecture profiles whose ELF encoding this checker understands.
# Default remains exactly the x86-64 release profile used by existing callers.
MACHINES = {"x86_64": 62, "aarch64": 183}


def check(data, allowed_osabi=(0,), allow_dynamic=False, *, architecture="x86_64"):
    def require(condition, reason):
        if not condition:
            raise InvalidElf(reason)

    def region(offset, size):
        require(offset <= len(data) and size <= len(data) - offset,
                "table or segment extends beyond file")
        return data[offset:offset + size]

    require(architecture in MACHINES, "unsupported userspace architecture")
    # The current AArch64 deliverables are static Rust utilities. A dynamic
    # interpreter/TLS/relocations profile has not been qualified on ARM.
    require(architecture != "aarch64" or not allow_dynamic,
            "AArch64 dynamic userspace profile is not supported")
    require(len(data) >= 64, "truncated ELF header")
    require(data[:7] == b"\x7fELF\x02\x01\x01", "expected ELF64 little-endian version 1")
    require(data[7] in allowed_osabi and data[8] == 0, "unsupported ELF OSABI/version")
    (kind, machine, version, entry, phoff, shoff, flags, ehsize, phsize,
     phnum, shsize, shnum, shstr) = struct.unpack_from("<HHIQQQIHHHHHH", data, 16)
    if allow_dynamic:
        require(kind in (2, 3), "expected ET_EXEC or ET_DYN")
    else:
        require(kind == 2, "expected static ET_EXEC")
    require(machine == MACHINES[architecture] and version == 1 and flags == 0,
            f"expected {architecture} native ELF ABI profile")
    if architecture == "aarch64":
        require(entry % 4 == 0, "AArch64 entry is not instruction-aligned")
    require(ehsize == 64 and phsize == 56 and 0 < phnum < 65535,
            "invalid/extended program-header layout")
    phbytes = phsize * phnum
    region(phoff, phbytes)
    # Match the common kernel ElfDecoder::program_header_bytes bounds. Keep
    # the stricter release profile above (e.g. no empty/extended table).
    require(phoff % 8 == 0 and phnum <= 256,
            "program-header table alignment or count outside kernel profile")
    phend = phoff + phbytes
    u64_max = (1 << 64) - 1
    entry_ok = kind == 3 and entry == 0
    stack = False
    has_dynamic = False
    has_interp = False
    # Match ElfDecoder::aux_program_headers: an optional PT_PHDR must
    # describe exactly the real table and its file-backed LOAD mapping.
    # Without a declaration a static executable may copy AT_PHDR to its
    # initial stack; an interpreted executable needs a mapped table.
    declared_phdr = None
    mapped_phdr = None
    loads = 0
    for i in range(phnum):
        typ, pf, off, va, _, fs, ms, align = struct.unpack_from("<IIQQQQQQ", data, phoff+i*56)
        region(off, fs)
        if typ == 2:
            has_dynamic = True
        if typ == 3:
            has_interp = True
        if typ == 6:
            require(declared_phdr is None, "duplicate PT_PHDR")
            require(off == phoff and fs == phbytes and ms == fs,
                    "PT_PHDR does not describe the exact program-header table")
            declared_phdr = va
        if not allow_dynamic:
            require(typ != 3, "PT_INTERP is outside the static profile")
            require(typ != 2, "PT_DYNAMIC/NEEDED is outside the static profile")
        if typ == 0x6474e551:
            stack = True
            require(not pf & 1, "executable GNU_STACK")
        if typ == 1:
            loads += 1
            require(fs <= ms, "LOAD filesz exceeds memsz")
            require(not (pf & 1 and pf & 2), "writable executable LOAD")
            require(align in (0, 1) or (align & (align-1) == 0 and va % align == off % align),
                    "invalid LOAD alignment")
            if architecture == "aarch64":
                require(align <= 4096 and va % 4096 == off % 4096,
                        "AArch64 LOAD does not match the 4 KiB page profile")
            require(va < (1 << 47) and ms <= (1 << 47)-va, "LOAD outside userspace")
            if pf & 1 and va <= entry < va + fs:
                entry_ok = True
            if off <= phoff and off + fs >= phend:
                address = va + (phoff - off)
                require(address <= u64_max and phbytes <= u64_max - address,
                        "mapped program-header address overflows")
                require(mapped_phdr is None or mapped_phdr == address,
                        "ambiguous program-header LOAD mappings")
                mapped_phdr = address
    require(declared_phdr is None or declared_phdr == mapped_phdr,
            "PT_PHDR is not the file-backed program-header LOAD mapping")
    require(not has_interp or mapped_phdr is not None,
            "interpreted executable has no mapped program-header table")
    require(loads and entry_ok, "entry is not in a file-backed executable LOAD")
    require(stack, "missing explicit non-executable GNU_STACK")
    if shoff == 0:
        require(shnum == 0, "section count without section headers")
        return {"loads": loads, "symbols": 0}
    require(shsize == 64 and shnum > 0, "invalid/extended section-header layout")
    region(shoff, shnum * shsize)
    sections = [struct.unpack_from("<IIQQQQIIQQ", data, shoff+i*64) for i in range(shnum)]
    dynsym_undefs = set()
    if allow_dynamic and has_dynamic:
        for sec in sections:
            _, typ, _, _, off, size, link, _, _, entsize = sec
            if typ != 11:
                continue
            require(entsize == 24 and size % 24 == 0 and link < shnum, "invalid symbol table")
            strings_sec = sections[link]
            require(strings_sec[1] == 3, "symbol table does not link to a string table")
            strings = region(strings_sec[4], strings_sec[5])
            for pos in range(off, off + size, 24):
                name, info, _, index, _, _ = struct.unpack_from("<IBBHQQ", data, pos)
                require(name < len(strings), "symbol name outside string table")
                end = strings.find(b"\0", name)
                require(end >= 0, "unterminated symbol name")
                if name and index == 0 and info >> 4 in (1, 2):
                    dynsym_undefs.add(strings[name:end])
    symbols = 0
    for sec in sections:
        _, typ, _, _, off, size, link, _, _, entsize = sec
        if typ != 8:  # NOBITS has no bytes in the file.
            region(off, size)
        if not allow_dynamic:
            require(typ != 6, "dynamic section/NEEDED outside static profile")
        if typ not in (2, 11):
            continue
        require(entsize == 24 and size % 24 == 0 and link < shnum, "invalid symbol table")
        strings_sec = sections[link]
        require(strings_sec[1] == 3, "symbol table does not link to a string table")
        strings = region(strings_sec[4], strings_sec[5])
        for pos in range(off, off+size, 24):
            name, info, _, index, _, _ = struct.unpack_from("<IBBHQQ", data, pos)
            require(name < len(strings), "symbol name outside string table")
            end = strings.find(b"\0", name)
            require(end >= 0, "unterminated symbol name")
            if name and index == 0 and info >> 4 in (1, 2):
                sym_name = strings[name:end]
                if not (allow_dynamic and has_dynamic and (typ == 11 or sym_name in dynsym_undefs)):
                    raise InvalidElf("undefined symbol: " + sym_name.decode("utf8", "replace"))
            symbols += 1
    return {"loads": loads, "symbols": symbols}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("files", type=Path, nargs="+")
    parser.add_argument("--arch", choices=tuple(MACHINES), default="x86_64",
                        help="required target ELF architecture (default: x86_64)")
    parser.add_argument("--allowed-osabi", type=int, action="append", default=None,
                        help="allowed ELF identification OSABI (default: System V=0)")
    parser.add_argument("--allow-dynamic", action="store_true",
                        help="allow ET_DYN, PT_INTERP, PT_DYNAMIC and undefined .dynsym imports")
    args = parser.parse_args()
    failed = False
    for path in args.files:
        try:
            result = check(path.read_bytes(), args.allowed_osabi or (0,), allow_dynamic=args.allow_dynamic,
                           architecture=args.arch)
            print(f"[ELF] OK {path} loads={result['loads']} symbols={result['symbols']}")
        except (OSError, InvalidElf, struct.error) as error:
            failed = True
            print(f"[ELF] FAIL {path}: {error}", file=sys.stderr)
    return int(failed)


if __name__ == "__main__":
    raise SystemExit(main())
