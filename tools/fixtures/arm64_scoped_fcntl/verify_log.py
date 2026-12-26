#!/usr/bin/env python3
"""Actual independent registry records, exact bytes and descriptor retirement."""
import argparse
from pathlib import Path
import re
import struct

def verify(serial):
    ready=re.findall(r"^\[ARM-APP-OWNER\] prepared id=(\d+) TTBR0=(0x[0-9a-f]+) image=/app/native_scoped_fcntl$",serial,re.M)
    exits=re.findall(r"^\[ARM-APP-OWNER\] retired id=(\d+) Exit\(0\) getpid_calls=2; actual root/frame/streams/cwd retired, one-shot result$",serial,re.M)
    captures=re.findall(r"^\[ARM-APP-CAPTURE\] stdout bytes=30 hex=([0-9a-f]+)$",serial,re.M)
    errors=re.findall(r"^\[ARM-APP-CAPTURE\] stderr bytes=0 hex=$",serial,re.M)
    grants=re.findall(r"^\[ARM-APP-GRANT\] actual file opens=2 explicit closes=3 reclaimed=3 reused=2; pinned backend anchor retired, no global FD authority$",serial,re.M)
    aliases=re.findall(r"^\[ARM-APP-GRANT-DUP\] local alias bindings=5 dup2 replaced=1 self no-ops=1; shared descriptions and stale bindings retired$",serial,re.M)
    peer=re.findall(r"^\[ARM-APP-PEER\] same registry retired independently: first=(\d+) second=(\d+), distinct kernel identities$",serial,re.M)
    if not (len(ready)==len(exits)==len(captures)==len(errors)==len(grants)==len(aliases)==2 and len(peer)==1):
        raise ValueError("two actual complete resource/grant records required")
    ids=[int(x[0]) for x in ready]
    if not (0<ids[0]<ids[1]<=0xffffffff and exits==[str(i) for i in ids] and list(map(int,peer[0]))==ids):
        raise ValueError("registry identity and retirement mismatch")
    for identity,capture in zip(ids,captures):
        tag,actual,data,inp=struct.unpack("<4sI16s6s",bytes.fromhex(capture))
        if (tag,actual,data,inp)!=(b"FCNT",identity,b"0123456789ABCDEF",b"stdin!"):
            raise ValueError("actual owner-captured file or input bytes mismatch")
    return ids

def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("serial",type=Path)
    args=parser.parse_args()
    print(f"ARM actual scoped Fcntl owners={verify(args.serial.read_text())}; copied bytes and complete grant retirement match")

if __name__=="__main__":
    main()
