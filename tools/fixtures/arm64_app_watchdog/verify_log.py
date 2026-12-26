#!/usr/bin/env python3
"""Prove actual guest cumulative time or actual negative IRQ/trap limit."""
import argparse
from pathlib import Path
import re
def verify(serial,mode):
    owner=re.findall(r"^\[ARM-APP-OWNER\] prepared id=(\d+) TTBR0=(0x[0-9a-f]+) image=/app/entry_budget_"+mode+r"$",serial,re.M)
    if len(owner)!=1:
        raise ValueError("one actual registered image required")
    identity=int(owner[0][0])
    if mode=="positive":
        captures=re.findall(r"^\[ARM-APP-CAPTURE\] stdout bytes=24 hex=([0-9a-f]+)$",serial,re.M)
        timer=re.findall(r"^\[ARM-APP-TIMER\] entries=(\d+) max_entry_observed_ns=(\d+) job_elapsed_ns=(\d+) entry_budget_ns=250000000 job_budget_ns=8000000000$",serial,re.M)
        if len(captures)!=1 or len(timer)!=1:
            raise ValueError("missing actual successful timer/capture witness")
        payload=bytes.fromhex(captures[0])
        if len(payload)!=24 or payload[:4]!=b"LONG" or payload[12:16]!=identity.to_bytes(4,"little") or payload[16:]!=b"watchdog":
            raise ValueError("wrong actual SDK identity or captured input")
        elapsed=int.from_bytes(payload[4:12],"little")
        entries,largest,job=map(int,timer[0])
        if not(400_000_000<=elapsed<=job<8_000_000_000 and 4<entries<=128 and largest>0):
            raise ValueError("cumulative guest time or finite real entry/job evidence missing")
        if "[ARM-APP-FAIL]" in serial or "[ARM-APP-ABORT]" in serial:
            raise ValueError("positive workload aborted")
        return f"actual id={identity} guest_elapsed_ns={elapsed} job_elapsed_ns={job} entries={entries} max_entry_observed_ns={largest}, no cumulative watchdog"
    if "[ARM-APP-OWNER] retired" in serial or "[Green Tea] ARM private VFS static application:" in serial:
        raise ValueError("a negative watchdog job must not publish successful exit")
    if len(re.findall(r"^\[ARM-APP-ABORT\] actual registry root/frame/streams/cwd/grants reclaimed; committed heap growth=\d+ bytes; no exit result$",serial,re.M))!=1:
        raise ValueError("no actual resource rollback proof")
    if mode=="hung":
        m=re.findall(r"^\[ARM-APP-FAIL\] bounded watchdog caught: actual IRQ id=(\d+) start=(\d+) due=(\d+) observed=(\d+) elapsed_ns=(\d+)$",serial,re.M)
        if len(m)!=1:
            raise ValueError("actual lower-EL IRQ deadline not seen")
        ident,start,due,observed,elapsed=map(int,m[0])
        if not(ident==identity and due-start==250_000_000 and observed>=due and elapsed==observed-start):
            raise ValueError("real watchdog did not retain the 250ms entry deadline")
        return f"actual nonreturning id={identity}: IRQ at elapsed_ns={elapsed} >=250ms, root and grants reclaimed, no exit result"
    if "[ARM-APP-FAIL] bounded trap budget exhausted entries=128" not in serial:
        raise ValueError("short repeating entries did not meet exact finite trap bound")
    return f"actual repeated SDK id={identity}: 128-entry trap budget exhausted, root and grants reclaimed, no exit result"

def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--mode",choices=("positive","hung","cap"),required=True)
    parser.add_argument("serial",type=Path)
    args=parser.parse_args()
    print(verify(args.serial.read_text(),args.mode))
if __name__=="__main__":
    main()
