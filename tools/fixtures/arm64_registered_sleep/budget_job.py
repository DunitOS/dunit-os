#!/usr/bin/env python3
"""Build/verify the actual near-8s private Sleep admission rejection."""
import argparse
import json
from pathlib import Path
import re
import struct
import subprocess
import sys
TOOLS=Path(__file__).resolve().parents[2]
sys.path.insert(0,str(TOOLS))
from pack_initrd import pack

def build(elf,out):
    subprocess.run([sys.executable,str(TOOLS/"check_userspace_elf.py"),"--arch","aarch64",elf],check=True)
    out.mkdir(parents=True,exist_ok=True)
    exe="/app/registered_sleep_budget";inp="/assets/sleep-input.bin"
    (out/"root-archive.bin").write_bytes(pack([(exe,elf.read_bytes()),(inp,b"sleep!")]))
    (out/"selector.txt").write_text(f"DUNIT-PRIVATE-STATIC-APP-1\n{exe}\n{inp}\n")
    m=json.loads((TOOLS/"arm64_native_call_markers.json").read_text())
    m["run"]["ready_marker"]="[Green Tea] ARM private VFS static application: image="+exe
    m["required"] += ["[ARM-APP-SLEEP] blocked id=","[ARM-APP-SLEEP] woke id=","[ARM-APP-SLEEP-SUMMARY] id=","rejected=1 IRQs=","[ARM-APP-CAPTURE] stdout bytes=34 hex=424e4421","Exit(0) getpid_calls=2; actual root/frame/streams/cwd retired, one-shot result","[ARM-APP-TIMER] entries=","unsupported=0 Exit(0); actual root and streams reclaimed; returns="]
    m["forbidden"] += ["[ARM-APP-FAIL]","[ARM-APP-ABORT]"]
    (out/"markers.json").write_text(json.dumps(m,indent=2)+"\n")

def verify(serial):
    p=re.findall(r"^\[ARM-APP-OWNER\] prepared id=(\d+) TTBR0=(0x[0-9a-f]+) image=/app/registered_sleep_budget$",serial,re.M)
    c=re.findall(r"^\[ARM-APP-CAPTURE\] stdout bytes=34 hex=([0-9a-f]+)$",serial,re.M)
    s=re.findall(r"^\[ARM-APP-SLEEP-SUMMARY\] id=(\d+) zero=0 blocked=(\d+) wakes=(\d+) rejected=1 IRQs=(\d+); actual owner transitions, no scheduler$",serial,re.M)
    t=re.findall(r"^\[ARM-APP-TIMER\] entries=(\d+) max_entry_observed_ns=(\d+) job_elapsed_ns=(\d+) entry_budget_ns=250000000 job_budget_ns=8000000000$",serial,re.M)
    blocks=re.findall(r"^\[ARM-APP-SLEEP\] blocked id=(\d+) generation=(\d+) timer_generation=(\d+) requested_ms=(\d+) start=(\d+) due=(\d+)$",serial,re.M)
    wakes=re.findall(r"^\[ARM-APP-SLEEP\] woke id=(\d+) generation=(\d+) timer_generation=(\d+) observed=(\d+) elapsed_ns=(\d+); actual GIC ACK/EOI, stale/duplicate wake rejected$",serial,re.M)
    if not(len(p)==len(c)==len(s)==len(t)==1):raise ValueError("missing real budget witnesses")
    tag,identity,completed,elapsed,rejected_elapsed,inp=struct.unpack("<4sIIQQ6s",bytes.fromhex(c[0])); sid,b,w,irqs=map(int,s[0]);entries,largest,total=map(int,t[0]);
    if not(tag==b"BND!" and inp==b"sleep!" and identity==sid==int(p[0][0]) and completed==b==w==irqs==len(blocks)==len(wakes) and completed>1 and 7_575_000_000<=elapsed<=total<8_000_000_000 and 0<=rejected_elapsed<500_000_000 and entries<=128 and largest>0):raise ValueError("remaining budget rejection or actual owner/timer mismatch")
    for i,(block,wake) in enumerate(zip(blocks,wakes)):
        ident,gen,timer_gen,ms,start,due=map(int,block);wid,wgen,wtime,seen,delta=map(int,wake)
        if not(ident==wid==identity and gen==wgen==i+1 and timer_gen==wtime and 0<ms<=500 and due-start==ms*1_000_000 and seen>=due and delta==seen-start):raise ValueError("bad actual completion")
    if "[ARM-APP-FAIL]" in serial or "[ARM-APP-ABORT]" in serial:raise ValueError("unexpected abort")
    return f"actual id={identity} completed={completed} guest_elapsed_ns={elapsed} refused_wait_call_ns={rejected_elapsed} job_ns={total}; EAGAIN, no shortened wait"

if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__);sub=p.add_subparsers(dest='command',required=True);a=sub.add_parser('build');a.add_argument('--elf',type=Path,required=True);a.add_argument('--out-dir',type=Path,required=True);v=sub.add_parser('verify');v.add_argument('serial',type=Path);args=p.parse_args()
    if args.command=='build':build(args.elf,args.out_dir)
    else:print(verify(args.serial.read_text()))
