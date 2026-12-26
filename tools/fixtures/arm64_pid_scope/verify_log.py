#!/usr/bin/env python3
"""Require two actual distinct registry IDs in the SDK-owned byte capture."""
import argparse
from pathlib import Path
import re

def verify(serial):
    ready=re.findall(r"^\[ARM-APP-OWNER\] prepared id=(\d+) TTBR0=(0x[0-9a-f]+) image=/app/native_pid_scope$",serial,re.M)
    exits=re.findall(r"^\[ARM-APP-OWNER\] retired id=(\d+) Exit\(0\) getpid_calls=4; actual root/frame/streams/cwd retired, one-shot result$",serial,re.M)
    captures=re.findall(r"^\[ARM-APP-CAPTURE\] stdout bytes=14 hex=([0-9a-f]+)$",serial,re.M)
    errors=re.findall(r"^\[ARM-APP-CAPTURE\] stderr bytes=0 hex=$",serial,re.M)
    peer=re.findall(r"^\[ARM-APP-PEER\] same registry retired independently: first=(\d+) second=(\d+), distinct kernel identities$",serial,re.M)
    if not (len(ready)==len(exits)==len(captures)==len(errors)==2 and len(peer)==1):
        raise ValueError("two complete actual owner/capture/retirement records required")
    ids=[int(x[0]) for x in ready]
    if not (0<ids[0]<ids[1]<=0xffffffff and exits==[str(i) for i in ids] and list(map(int,peer[0]))==ids):
        raise ValueError("registry identities or retirement mismatch")
    for identity,capture in zip(ids,captures):
        if bytes.fromhex(capture)!=b"PID1"+identity.to_bytes(4,"little")+b"native":
            raise ValueError("actual SDK PID bytes do not match selected owner")
    return ids,[root for _,root in ready]

def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("serial",type=Path)
    args=parser.parse_args()
    ids,roots=verify(args.serial.read_text())
    print(f"ARM SDK GetPid actual owners={ids} roots={roots}; captures match, distinct identities after true cleanup")

if __name__=="__main__":
    main()
