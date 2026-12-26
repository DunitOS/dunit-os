#!/usr/bin/env python3
"""Fail-closed linked AP EL0 entry/vector and immutable fixture guard."""
import argparse
import hashlib
import struct
from pathlib import Path

STUB_SHA = 'e86e949b8b57ee5955035a7152a9b459b638efbd82a4d72b578962a144f5af45'
USER_WORDS = (0xf81f0fe0, 0xf94003e1, 0xd4000001, 0xd2400022, 0xeb02001f,
              0x54000081, 0xf9400065, 0xd4200000, 0xf9000080, 0xd4200000,
              0xd4000021, 0xd4200000)


def need(ok, message):
    if not ok:
        raise ValueError(message)


def guard(data):
    need(data[:6] == b'\x7fELF\x02\x01', 'ELF64 little endian required')
    hd = struct.unpack_from('<16sHHIQQQIHHHHHH', data)
    _, typ, machine, _, _, phoff, shoff, _, ehlen, phsize, phnum, shsize, shnum, shstr = hd
    need((typ, machine, ehlen, phsize, shsize) == (2, 183, 64, 56, 64), 'not AArch64 ET_EXEC')
    need(0 < phnum <= 64 and 0 < shnum <= 256 and shstr < shnum, 'unbounded headers')
    sections = [struct.unpack_from('<IIQQQQIIQQ', data, shoff+i*shsize) for i in range(shnum)]
    def body(s):
        _, _, _, _, off, size, *_ = s
        need(off + size <= len(data), 'section bounds')
        return data[off:off+size]
    names = body(sections[shstr])
    def cstring(buf, off):
        need(off < len(buf) and buf.find(b'\0', off) >= off, 'string bounds')
        return buf[off:buf.index(b'\0', off)].decode('ascii')
    byname = {cstring(names,s[0]): (i,s) for i,s in enumerate(sections)}
    need(not any(s[1] in (4,9) and s[5] for s in sections), 'linked relocations forbidden')
    stub_idx, stub = byname['.arm_secondary_el0']
    need(stub[2] == 6 and stub[5] == 4096 and stub[3] % 4096 == 0 and stub[8] == 4096, 'stub not one aligned AX page')
    need(hashlib.sha256(body(stub)).hexdigest() == STUB_SHA, 'unexpected relocated entry/vector instructions')
    programs = [struct.unpack_from('<IIQQQQQQ',data,phoff+i*phsize) for i in range(phnum)]
    def flags(va, size):
        hits=[p[1] for p in programs if p[0]==1 and p[3]<=va and va+size<=p[3]+p[5]]
        need(len(hits)==1,'ambiguous/not file-backed PT_LOAD')
        return hits[0]
    need(flags(stub[3],4096)==5,'stub not mapped R-X PT_LOAD')
    symbols = {}
    _, symtab = byname['.symtab']
    strings = body(sections[symtab[6]])
    need(symtab[9] == 24 and symtab[5] % 24 == 0, 'bad symtab')
    for no, info, other, idx, va, size in struct.iter_unpack('<IBBHQQ',body(symtab)):
        name=cstring(strings,no)
        if name.startswith('green_tea_arm_ap_'):
            need(name not in symbols,'duplicate AP fixture symbol')
            symbols[name]=(idx,va,size)
    def sym(s):return symbols['green_tea_arm_ap_'+s]
    need(sym('el0_stub')[:2]==(stub_idx,stub[3]) and sym('el0_end')[1]==stub[3]+4096,'stub bounds symbols')
    idx,start,_=sym('user_start'); end=sym('user_end')[1]
    expected=struct.pack('<'+'I'*len(USER_WORDS),*USER_WORDS)
    need(end-start==len(expected),'unexpected fixture length')
    ro=sections[idx]
    need(ro[2]&7==2 and flags(start,len(expected))==4,'fixture source not immutable/nonexec')
    off=start-ro[3]
    need(0<=off<=ro[5]-len(expected) and body(ro)[off:off+len(expected)]==expected,'unexpected user fixture instructions')
    for name,offset in [('after_svc',12),('guard_load',24),('code_write',32),('reject_entry',40)]:
        need(sym('user_'+name)[:2]==(idx,start+offset),f'bad {name} ELR offset')
    # The pinned 4096-byte symbol contains only the audited local entry,
    # return paths and actual 16 vectors. Independent branch-target sweep
    # also rejects any direct or register-indirect call outside that page.
    raw=body(stub)
    for i,(ins,) in enumerate(struct.iter_unpack('<I',raw)):
        if not ins: continue
        pc=4*i
        need(ins&0xfc000000 != 0x94000000 and ins&0xfffffc1f != 0xd63f0000,'external calls forbidden')
        # B/BL immediate, conditional B, CBZ/NZ, TBZ/NZ.
        bits=None
        if ins&0x7c000000 == 0x14000000: bits=(ins&0x03ffffff,26)
        elif ins&0xff000010 == 0x54000000 or ins&0x7e000000 == 0x34000000: bits=((ins>>5)&0x7ffff,19)
        elif ins&0x7e000000 == 0x36000000: bits=((ins>>5)&0x3fff,14)
        if bits:
            imm,n=bits
            if imm&(1<<(n-1)): imm-=1<<n
            need(0<=pc+imm*4<4096,'nonlocal branch target')
    return len(expected)


if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__);p.add_argument('elf',type=Path);args=p.parse_args()
    count=guard(args.elf.read_bytes())
    print(f'AP EL0 ELF: one exact reviewed 4096-byte AX/R-X stub/vector page, {count}-byte immutable fixture, no relocations/calls/nonlocal branches; verified ELR offsets PASS')
