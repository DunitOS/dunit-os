#!/usr/bin/env python3
"""Verify exact reviewed isolated child PMM code, including actual byte
SpinLock acquire/release and common bitmap transaction, no external calls.
All memory accesses of the pinned callee are to its same-low-VA control
object, checked bitmap slice, actual owned child data sentinel, a pair of
saved x19,x20 on its own stack, and fixed 32-byte result; any changed
compiler output requires independent review before updating hashes."""
import argparse,hashlib,pathlib,re,subprocess
parser=argparse.ArgumentParser()
parser.add_argument("elf",type=pathlib.Path)
parser.add_argument("--objdump",default="llvm-objdump")
args=parser.parse_args()
section=".arm_secondary_compute"
reviewed={
"green_tea_arm_secondary_compute":(96,"d47e1b07797dd4394bcd8a873766df56240a9cbcccd846bd9b79951321147fdf"),
"green_tea_arm_secondary_atomic":(716,"49650b8483360bf85d7331da4fee7811478a81d4559f1e011925a2369193df5e"),
"green_tea_arm_secondary_child_pmm":(1800,"fe8f8928bfd452a3ffd6a60cda492784438f9cdd432c18d7c0af79a0c7f57aa0"),
}
def run(*cmd):return subprocess.check_output(cmd,text=True)
row=next(x for x in run("readelf","-W","-S",str(args.elf)).splitlines() if section in x)
m=re.search(r"\.arm_secondary_compute\s+PROGBITS\s+([0-9a-f]+)\s+([0-9a-f]+)\s+([0-9a-f]+)\s+[0-9a-f]+\s+(\S+)\s+\d+\s+\d+\s+(\d+)",row)
assert m,row
start,off,size=(int(m[i],16) for i in [1,2,3])
assert 0<size<=4096 and start%4096==0 and m[4]=="AX" and int(m[5])>=4096
end=start+size
rx=[]
for line in run("readelf","-W","-l",str(args.elf)).splitlines():
    f=line.split()
    if f and f[0]=="LOAD":
        va,memsz=int(f[2],16),int(f[5],16)
        flags=f[6:-1]
        if va<=start and end<=va+memsz and "E" in flags and "R" in flags and "W" not in flags:rx.append(line)
assert len(rx)==1
assert "There are no relocations" in run("readelf","-W","-r",str(args.elf))
binary=args.elf.read_bytes()
symbols={}
for line in run("nm","-S","--defined-only",str(args.elf)).splitlines():
    f=line.split()
    if len(f)==4 and f[3] in reviewed:
        entry,length=int(f[0],16),int(f[1],16)
        expected_len,expected_hash=reviewed[f[3]]
        assert start<=entry and entry+length<=end and length==expected_len
        body=binary[off+entry-start:off+entry-start+length]
        assert hashlib.sha256(body).hexdigest()==expected_hash,f"unreviewed compiler instructions: {f[3]}"
        symbols[f[3]]=(entry,entry+length)
assert len(symbols)==3
ranges=sorted(symbols.values())
assert ranges[0][0]==start and ranges[-1][1]==end and all(a[1]==b[0] for a,b in zip(ranges,ranges[1:]))
dis=run(args.objdump,"--disassemble",f"--section={section}",str(args.elf))
addresses=[]
exclusive_loads=exclusive_stores=byte_loads=byte_stores=byte_releases=0
for line in dis.splitlines():
    m=re.match(r"^\s*([0-9a-f]+):\s+[0-9a-f]{8}\s+(\S+)(.*)$",line)
    if not m:continue
    pc,mn,ops=int(m[1],16),m[2],m[3].strip()
    addresses.append(pc)
    fn=next((x for x,(a,b) in symbols.items() if a<=pc<b),None)
    assert fn
    assert mn not in {"bl","blr","br","adrp","svc","hvc","smc","msr"},line
    if mn=="b" or mn.startswith("b.") or mn in {"cbz","cbnz","tbz","tbnz","adr"}:
        targets=re.findall(r"0x([0-9a-f]{12,16})",ops)
        a,b=symbols[fn]
        assert len(targets)==1 and a<=int(targets[0],16)<b,line
    if mn=="mrs":assert "CNTVCT_EL0" in ops,line
    if mn=="ldaxr":exclusive_loads+=1
    if mn=="stlxr":exclusive_stores+=1
    if fn=="green_tea_arm_secondary_child_pmm":
        if mn=="ldaxrb":byte_loads+=1
        if mn=="stxrb":byte_stores+=1
        if mn=="stlrb":byte_releases+=1
        if mn=="dc":assert ops.startswith("cvac,"),line
assert addresses==list(range(start,end,4))
assert exclusive_loads and exclusive_stores and byte_loads and byte_stores and byte_releases
print(f"AP child PMM ELF: {size} bytes, three exact reviewed RX Rust leaf symbols, no relocations/external calls, {byte_loads} LDAXRB/{byte_stores} STXRB actual lock sites and {byte_releases} STLRB releases; actual common bitmap transaction; verified instruction hashes PASS")
