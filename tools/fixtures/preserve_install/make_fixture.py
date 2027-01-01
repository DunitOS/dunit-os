#!/usr/bin/env python3
"""Disposable sparse GPT dual-boot fixtures with real FAT files and exact witnesses."""
from pathlib import Path
import hashlib, json, os, struct, subprocess, sys, uuid, zlib
M = 1024*1024
B = 512
DISK_MIB = 12*1024
COUNT = 128
ENTRY = 128
BLOCKS = DISK_MIB*M//B
ROOT = Path(__file__).resolve().parent
SLOTS = {
  1: ("C12A7328-F81F-11D2-BA4B-00A0C93EC93B", 1, 65, "EFI – existing"),
  4: ("EBD0A0A2-B9E5-4433-87C0-68B6B72699C7", 960, 1024, "Данные другой ОС"),
 12: ("0FC63DAF-8483-4772-8E79-3D69D8477DE4", 11264, 11328, "After Dunit"),
}
TARGET = ("EBD0A0A2-B9E5-4433-87C0-68B6B72699C7",1024,11264,"Selected target")
def guid(value): return uuid.UUID(value).bytes_le
def fixed_guid(index): return uuid.UUID(f"00112233-4455-6677-8899-{index:012x}").bytes_le
def part_entry(index, spec):
    typ,start,end,name=spec
    value=bytearray(ENTRY)
    value[:16]=guid(typ); value[16:32]=fixed_guid(index)
    struct.pack_into("<QQQ", value,32,start*M//B,end*M//B-1, 0x1000000000000000 if index==4 else 0)
    encoded=name.encode("utf-16le"); value[56:56+len(encoded)]=encoded
    return value
def header(side, array):
    current=1 if side=="primary" else BLOCKS-1
    other=BLOCKS-1 if side=="primary" else 1
    entries=2 if side=="primary" else BLOCKS-33
    b=bytearray(B); b[:8]=b"EFI PART"
    struct.pack_into("<IIIIQQQQ",b,8,0x10000,92,0,0,current,other,34,BLOCKS-34)
    b[56:72]=fixed_guid(99)
    struct.pack_into("<QIII",b,72,entries,COUNT,ENTRY,zlib.crc32(array)&0xffffffff)
    struct.pack_into("<I",b,16,zlib.crc32(b[:92])&0xffffffff);return b
def sparse_copy(src, target, offset):
    with src.open("rb") as f:
        while chunk:=f.read(M):
            if any(chunk):
                target.seek(offset);target.write(chunk)
            offset+=len(chunk)
def run(*a): subprocess.run(a,check=True,stdout=subprocess.DEVNULL)
def hash_region(f,start,end):
    f.seek(start*M); h=hashlib.sha256()
    for _ in range(end-start):
        data=f.read(M);assert len(data)==M;h.update(data)
    return h.hexdigest()
def template(index):
    p=ROOT/f"neighbor-{index}.fat"
    if p.exists(): raise RuntimeError(f"refuse overwrite: {p}")
    with p.open("xb") as f:f.truncate(64*M)
    run("mkfs.fat","-F","32","-s","1","-n",f"NEIGHBOR{index}",str(p))
    witness=ROOT/f"neighbor-{index}.txt"
    witness.write_text(f"Existing OS file: preserve exactly. slot={index}\n")
    run("mmd","-i",str(p),"::/EFI")
    run("mmd","-i",str(p),"::/EFI/OTHER")
    run("mcopy","-i",str(p),str(witness),"::/EFI/OTHER/marker.txt")
    return p
def create(mode, templates):
    p=ROOT/f"{mode}.img"; parts=dict(SLOTS)
    if mode=="selected":parts[7]=TARGET
    array=bytearray(COUNT*ENTRY)
    for index,spec in parts.items(): array[(index-1)*ENTRY:index*ENTRY]=part_entry(index,spec)
    mbr=bytearray(B); mbr[0:16]=b"OTHER OS BOOT!!!"; mbr[440:444]=b"OSID"
    mbr[446:462]=bytes([0,0,2,0,0xee,0xff,0xff,0xff])+struct.pack("<II",1,min(BLOCKS-1,0xffffffff));mbr[510:512]=b"\x55\xaa"
    with p.open("xb+") as f:
        f.truncate(DISK_MIB*M)
        for lba,data in ((0,mbr),(1,header("primary",array)),(2,array),(BLOCKS-33,array),(BLOCKS-1,header("backup",array))):
            f.seek(lba*B);f.write(data)
        for index,(_,start,end,_) in SLOTS.items():sparse_copy(templates[index],f,start*M)
        if mode=="selected":
            for at in (1024*M,6144*M,11264*M-512):
                f.seek(at);f.write(b"SELECTED PARTITION: AUTHORIZED REPLACEMENT".ljust(B,b'!'))
        f.flush();os.fsync(f.fileno())
        expected={"mbr_sha256":hashlib.sha256(mbr).hexdigest(),"disk_guid":fixed_guid(99).hex(),"original_entries":{str(i):part_entry(i,s).hex() for i,s in parts.items()},"neighbors":{str(i):{"first_mib":s[1],"end_mib":s[2],"sha256":hash_region(f,s[1],s[2])} for i,s in SLOTS.items()},"target_first_lba":1024*M//B,"target_last_lba":11264*M//B-1,"mode":mode}
    (ROOT/f"{mode}-before.json").write_text(json.dumps(expected,indent=2)+"\n")
    print(f"{mode}: {p}, target range {expected['target_first_lba']}..{expected['target_last_lba']}; preserved three actual FAT neighbors")
if __name__=="__main__":
    templates={i:template(i) for i in SLOTS}
    for mode in ("free","selected"):create(mode,templates)
