#!/usr/bin/env python3
"""Check real owner identities, native monotonic delays, exact IRQ generations."""
import argparse
from pathlib import Path
import re
import struct

def verify(serial):
    owners=re.findall(r"^\[ARM-APP-OWNER\] prepared id=(\d+) TTBR0=(0x[0-9a-f]+) image=/app/registered_sleep$",serial,re.M)
    exits=re.findall(r"^\[ARM-APP-OWNER\] retired id=(\d+) Exit\(0\) getpid_calls=4; actual root/frame/streams/cwd retired, one-shot result$",serial,re.M)
    blocks=re.findall(r"^\[ARM-APP-SLEEP\] blocked id=(\d+) generation=(\d+) timer_generation=(\d+) requested_ms=(\d+) start=(\d+) due=(\d+)$",serial,re.M)
    wakes=re.findall(r"^\[ARM-APP-SLEEP\] woke id=(\d+) generation=(\d+) timer_generation=(\d+) observed=(\d+) elapsed_ns=(\d+); actual GIC ACK/EOI, stale/duplicate wake rejected$",serial,re.M)
    summaries=re.findall(r"^\[ARM-APP-SLEEP-SUMMARY\] id=(\d+) zero=1 blocked=3 wakes=3 rejected=2 IRQs=3; actual owner transitions, no scheduler$",serial,re.M)
    captures=re.findall(r"^\[ARM-APP-CAPTURE\] stdout bytes=38 hex=([0-9a-f]+)$",serial,re.M)
    timers=re.findall(r"^\[ARM-APP-TIMER\] entries=(\d+) max_entry_observed_ns=(\d+) job_elapsed_ns=(\d+) entry_budget_ns=250000000 job_budget_ns=8000000000$",serial,re.M)
    peer=re.findall(r"^\[ARM-APP-PEER\] same registry retired independently: first=(\d+) second=(\d+), distinct kernel identities$",serial,re.M)
    if not(len(owners)==len(exits)==len(summaries)==len(captures)==len(timers)==2 and len(blocks)==len(wakes)==6 and len(peer)==1):raise ValueError("missing real owner/timer/capture records")
    ids=[int(x[0]) for x in owners]
    if ids[0]>=ids[1] or list(map(int,exits))!=ids or list(map(int,summaries))!=ids or list(map(int,peer[0]))!=ids:raise ValueError("owner mismatch")
    report=[]
    for i,identity in enumerate(ids):
        tag,actual,a,b,c,inp=struct.unpack("<4sIQQQ6s",bytes.fromhex(captures[i]))
        if(tag,actual,inp)!=(b"SLEP",identity,b"sleep!"):raise ValueError("actual SDK capture mismatch")
        guest_elapsed=(a,b,c); entries,largest,total=map(int,timers[i]);irq_elapsed=[]
        if not(0<entries<=128 and largest>0 and sum(guest_elapsed)<=total<8_000_000_000):raise ValueError("watchdog/job bounds invalid")
        for k,ms in enumerate((75,120,500)):
            ident,gen,timer_gen,requested,start,due=map(int,blocks[i*3+k]);wid,wgen,wtime,seen,elapsed=map(int,wakes[i*3+k]);
            if not (ident==wid==identity and gen==wgen==k+1 and timer_gen==wtime and requested==ms and due-start==ms*1_000_000 and seen>=due and elapsed==seen-start and guest_elapsed[k]>=ms*1_000_000):raise ValueError("real blocked/wake generation or elapsed mismatch")
            irq_elapsed.append(elapsed)
        report.append(f"owner={identity} guest_elapsed={guest_elapsed} IRQ_elapsed={irq_elapsed} job_ns={total} entries={entries}")
    if "[ARM-APP-FAIL]" in serial or "[ARM-APP-ABORT]" in serial:raise ValueError("unexpected abort")
    return report

if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__);parser.add_argument("serial",type=Path);args=parser.parse_args()
    print("\n".join(verify(args.serial.read_text())))
