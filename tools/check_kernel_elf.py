#!/usr/bin/env python3
"""Check native kernel architecture, entry and bounded ELF LOAD/BSS geometry."""
import argparse
from pathlib import Path
import struct

MACHINES = {"x86_64": 62, "aarch64": 183}


def validate_bytes(data: bytes, architecture: str = "x86_64") -> dict:
    def require(condition, reason):
        if not condition:
            raise ValueError(reason)
    require(len(data) >= 64 and data[:7] == b"\x7fELF\x02\x01\x01",
            "expected ELF64 little endian v1")
    kind, machine, version, entry, phoff, shoff, flags, ehsize, phsize, phnum, shsize, shnum, strings = (
        struct.unpack_from("<HHIQQQIHHHHHH", data, 16))
    require(kind == 2 and machine == MACHINES[architecture] and version == 1 and flags == 0,
            f"expected executable {architecture} kernel")
    require(ehsize == 64 and phsize == 56 and 0 < phnum < 65535
            and 64 <= phoff <= len(data) and phsize*phnum <= len(data)-phoff,
            "invalid kernel program headers")
    loads = []
    for i in range(phnum):
        p = struct.unpack_from("<IIQQQQQQ", data, phoff+i*phsize)
        if p[0] != 1:
            continue
        _, pf, offset, addr, _, filesz, memsz, align = p
        require(offset <= len(data) and filesz <= len(data)-offset and filesz <= memsz
                and 0xffff800000000000 <= addr and addr+memsz <= 1<<64, "invalid LOAD bounds")
        require(not (pf & 1 and pf & 2) and (align in (0, 1)
                or align & (align-1) == 0 and addr % align == offset % align),
                "invalid LOAD permissions or alignment")
        loads.append(p)
    require(any(p[1] & 1 and p[3] <= entry < p[3]+p[5] for p in loads),
            "kernel entry not in executable file-backed LOAD")
    require(shsize == 64 and 0 < strings < shnum and 64 <= shoff <= len(data)
            and shsize*shnum <= len(data)-shoff, "invalid section header table")
    sections = [struct.unpack_from("<IIQQQQIIQQ", data, shoff+i*shsize) for i in range(shnum)]
    names = sections[strings]
    require(names[1] == 3 and names[4] <= len(data) and names[5] <= len(data)-names[4],
            "invalid kernel section names")
    table = data[names[4]:names[4]+names[5]]
    named = {}
    for s in sections:
        end = table.find(b"\0", s[0])
        require(end >= 0, "invalid kernel section name")
        named[table[s[0]:end]] = s
    bss = named.get(b".bss")
    if bss is None:
        # The ARM EL1 bootstrap may have no BSS at all; the production x86
        # kernel retains its existing explicit BSS invariant.
        require(architecture == "aarch64", "missing kernel BSS")
        result = {"bss_bytes": 0, "data_file_bytes": 0, "data_memory_bytes": 0}
    else:
        require(bss[1] == 8, ".bss must be NOBITS")
        containing = [p for p in loads if p[3] <= bss[3] and bss[3]+bss[5] <= p[3]+p[6]]
        require(len(containing) == 1, "BSS must be contained in one LOAD")
        p = containing[0]
        require(p[3]+p[5] <= bss[3], "LOAD file bytes cover BSS; place GOT/data before NOLOAD BSS")
        result = {"bss_bytes": bss[5], "data_file_bytes": p[5], "data_memory_bytes": p[6]}
    return {"file_bytes": len(data), **result}


def validate(path: Path, architecture: str = "x86_64") -> dict:
    return validate_bytes(Path(path).read_bytes(), architecture)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("elf", type=Path)
    parser.add_argument("--arch", choices=tuple(MACHINES), default="x86_64")
    args = parser.parse_args()
    print("[KERNEL-ELF]", validate(args.elf, args.arch))
