#!/usr/bin/env python3
"""Fail closed if the linked AP Rust service is not an isolated bounded RX leaf.

The private AP cannot call ordinary kernel text, read arbitrary objects,
use a global allocator, or panic. Check the actual linked instructions,
not source annotations. A compiler change that requires a new pattern
must be separately reviewed rather than silently relaxing this guard.
"""
import argparse
import pathlib
import re
import subprocess

parser=argparse.ArgumentParser()
parser.add_argument("elf",type=pathlib.Path)
parser.add_argument("--objdump",default="llvm-objdump")
args=parser.parse_args()
SECTION=".arm_secondary_compute"

def run(*cmd):
    return subprocess.check_output(cmd,text=True)

sections=run("readelf","-W","-S",str(args.elf))
row=next((x for x in sections.splitlines() if SECTION in x),None)
assert row is not None, "missing isolated compute section"
m=re.search(r"\.arm_secondary_compute\s+PROGBITS\s+([0-9a-f]+)\s+[0-9a-f]+\s+([0-9a-f]+)\s+[0-9a-f]+\s+(\S+)\s+\d+\s+\d+\s+(\d+)",row)
assert m, row
start,size=int(m[1],16),int(m[2],16)
assert 0<size<=4096 and start%4096==0 and size%4==0
assert m[3]=="AX" and int(m[4])>=4096, "not separately aligned RX section"
end=start+size
loads=run("readelf","-W","-l",str(args.elf))
rx=[]
for line in loads.splitlines():
    fields=line.split()
    if fields and fields[0]=="LOAD":
        va,memsz=int(fields[2],16),int(fields[5],16)
        flags=fields[6:-1]
        if va<=start and end<=va+memsz and "E" in flags and "R" in flags and "W" not in flags:
            rx.append(line)
assert len(rx)==1, "compute service not exclusively in RX PT_LOAD"
symbol=next(x for x in run("nm","-S","--defined-only",str(args.elf)).splitlines() if x.endswith(" green_tea_arm_secondary_compute"))
fields=symbol.split()
assert int(fields[0],16)==start and int(fields[1],16)==size
assert "There are no relocations" in run("readelf","-W","-r",str(args.elf))
disasm=run(args.objdump,"--disassemble",f"--section={SECTION}",str(args.elf))
allowed={
    "add","sub","adds","subs","cmn","cmp","ccmn","ccmp","lsl","lsr","ror",
    "eor","eon","and","orr","orn","mvn","mov","movz","movk",
    "csel","csinc","cset","nop","ret",
}
instructions=[]
for line in disasm.splitlines():
    match=re.match(r"^\s*([0-9a-f]+):\s+[0-9a-f]{8}\s+(\S+)(.*)$",line)
    if not match:
        continue
    addr,mnemonic,ops=int(match[1],16),match[2],match[3].strip()
    assert start<=addr<end
    instructions.append(addr)
    if mnemonic=="b" or mnemonic.startswith("b.") or mnemonic in {"cbz","cbnz","tbz","tbnz","adr"}:
        # Internal branch/PC witness only. No external branch or data.
        targets=re.findall(r"0x([0-9a-f]{12,16})",ops)
        assert len(targets)==1 and start<=int(targets[0],16)<end, line
        if mnemonic=="adr":
            dest=ops.split(",",1)[0].strip()
            assert dest not in {"x5","w5","sp","wsp"} and not re.fullmatch(r"[xw](?:1[9]|2[0-9]|30)",dest),line
    elif mnemonic in {"str","stp"}:
        # Result pointer x5 only, no stack/global/device/user memory.
        out=re.search(r"\[x5(?:, #(0x[0-9a-f]+|[0-9]+))?\]$",ops)
        assert out, line
        off=int(out[1],0) if out[1] else 0
        assert off%8==0 and off+(16 if mnemonic=="stp" else 8)<=24,line
        assert re.match(r"x\d+,\s*(?:x\d+,\s*)?\[",ops),line
    else:
        assert mnemonic in allowed,line
        if mnemonic=="ret":
            assert ops in {"","x30"},line
        else:
            assert "[" not in ops and "sp" not in ops,line
            if mnemonic not in {"cmp","cmn","ccmp","ccmn","nop"}:
                dest=ops.split(",",1)[0].strip()
                # Output pointer is immutable; no callee-saved register
                # clobber (this intentionally stack-free service is a leaf).
                assert dest not in {"x5","w5","sp","wsp"} and not re.fullmatch(r"[xw](?:19|2[0-9]|30)",dest),line
assert instructions==list(range(start,end,4)), "incomplete instruction coverage"
assert "ret" in disasm
print(f"AP Rust compute ELF: {size} bytes, AX alignment4096, RX segment, no relocations/calls/external branches or loads, bounded x5 output stores, {len(instructions)} reviewed instructions PASS")
