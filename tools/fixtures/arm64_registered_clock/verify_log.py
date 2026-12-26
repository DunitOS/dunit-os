#!/usr/bin/env python3
"""Correlate actual SDK clock bytes with independently retired task owners."""
import argparse
from pathlib import Path
import re
import struct

def verify(serial):
    ready=re.findall(r"^\[ARM-APP-OWNER\] prepared id=(\d+) TTBR0=(0x[0-9a-f]+) image=/app/native_registered_clock$",serial,re.M)
    exits=re.findall(r"^\[ARM-APP-OWNER\] retired id=(\d+) Exit\(0\) getpid_calls=4; actual root/frame/streams/cwd retired, one-shot result$",serial,re.M)
    captures=re.findall(r"^\[ARM-APP-CAPTURE\] stdout bytes=30 hex=([0-9a-f]+)$",serial,re.M)
    errors=re.findall(r"^\[ARM-APP-CAPTURE\] stderr bytes=0 hex=$",serial,re.M)
    peer=re.findall(r"^\[ARM-APP-PEER\] same registry retired independently: first=(\d+) second=(\d+), distinct kernel identities$",serial,re.M)
    if not (len(ready)==len(exits)==len(captures)==len(errors)==2 and len(peer)==1):
        raise ValueError("two actual complete resource/clock records required")
    ids=[int(x[0]) for x in ready]
    if not (0<ids[0]<ids[1]<=0xffffffff and exits==[str(i) for i in ids] and list(map(int,peer[0]))==ids):
        raise ValueError("registry identity and retirement mismatch")
    values=[]
    for identity,capture in zip(ids,captures):
        tag,actual,first,last,sample=struct.unpack("<4sIQQ6s",bytes.fromhex(capture))
        if (tag,actual,sample)!=(b"CLK1",identity,b"actual") or not 0<first<last:
            raise ValueError("bad actual owner-captured clock data")
        values.append((first,last))
    if values[0][1]>values[1][0]:
        raise ValueError("clock regressed between retired task owners")
    return ids,values

def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("serial",type=Path)
    args=parser.parse_args()
    ids,values=verify(args.serial.read_text())
    print(f"ARM actual registered owner clocks ids={ids} monotonic_ns={values}; captures and retirement match")

if __name__=="__main__":
    main()
