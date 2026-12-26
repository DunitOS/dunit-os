#!/usr/bin/env python3
"""Verify distinct actual scope identities, cross-service owner generations, native output and timers."""
import argparse
from pathlib import Path
import re
import struct

def verify(serial):
    owners=re.findall(r"^\[ARM-APP-OWNER\] prepared id=(\d+) TTBR0=(0x[0-9a-f]+) image=/app/registered_wait_set$",serial,re.M)
    exits=re.findall(r"^\[ARM-APP-OWNER\] retired id=(\d+) Exit\(0\) getpid_calls=2; actual root/frame/streams/cwd retired, one-shot result$",serial,re.M)
    summaries=re.findall(r"^\[ARM-APP-WAITSET-SUMMARY\] id=(\d+) immediate=5 blocked=3 wakes=3 rejected=12 IRQs=3; private local descriptors/timer, no Process$",serial,re.M)
    sleep=re.findall(r"^\[ARM-APP-SLEEP-SUMMARY\] id=(\d+) zero=1 blocked=1 wakes=1 rejected=0 IRQs=1; actual owner transitions, no scheduler$",serial,re.M)
    grants=re.findall(r"^\[ARM-APP-GRANT\] actual file opens=2 explicit closes=1 reclaimed=1 reused=1; pinned backend anchor retired, no global FD authority$",serial,re.M)
    captures=re.findall(r"^\[ARM-APP-CAPTURE\] stdout bytes=62 hex=([0-9a-f]+)$",serial,re.M)
    timers=re.findall(r"^\[ARM-APP-TIMER\] entries=(\d+) max_entry_observed_ns=(\d+) job_elapsed_ns=(\d+) entry_budget_ns=250000000 job_budget_ns=8000000000$",serial,re.M)
    blocks=re.findall(r"^\[ARM-APP-(WAITSET|SLEEP)\] blocked id=(\d+) generation=(\d+) timer_generation=(\d+)(?: requested_ms=30)? start=(\d+) due=(\d+)$",serial,re.M)
    wakes=re.findall(r"^\[ARM-APP-(WAITSET|SLEEP)\] woke id=(\d+) generation=(\d+) timer_generation=(\d+) observed=(\d+) elapsed_ns=(\d+)(?: result=(-?\d+))?; (?:exact snapshot checked result/copy before Ready, actual GIC ACK/EOI|actual GIC ACK/EOI, stale/duplicate wake rejected)$",serial,re.M)
    peer=re.findall(r"^\[ARM-APP-PEER\] same registry retired independently: first=(\d+) second=(\d+), distinct kernel identities$",serial,re.M)
    if not(len(owners)==len(exits)==len(summaries)==len(sleep)==len(grants)==len(captures)==len(timers)==2 and len(blocks)==len(wakes)==8 and len(peer)==1):raise ValueError('incomplete actual owner/wait resource witnesses')
    ids=[int(x[0]) for x in owners]
    if not(0<ids[0]<ids[1] and list(map(int,exits))==list(map(int,summaries))==list(map(int,sleep))==list(map(int,peer[0]))==ids):raise ValueError('owners do not match exact retirement')
    report=[]
    for i,identity in enumerate(ids):
        tag,actual,a,b,c,d,data,inp=struct.unpack('<4sIQQQQ16s6s',bytes.fromhex(captures[i])); measured=(a,b,c,d)
        entries,largest,total=map(int,timers[i]);irq_elapsed=[]
        if not(tag==b'WAIT' and actual==identity and data==b'0123456789ABCDEF' and inp==b'stdin!' and 0<entries<=128 and largest>0 and sum(measured)<=total<8_000_000_000):raise ValueError('actual native capture or job time mismatch')
        for k,(kind,minimum,result) in enumerate(zip(('WAITSET','SLEEP','WAITSET','WAITSET'),(120_000_000,30_000_000,160_000_000,100_000_000),('1','','0','0'))):
            block=blocks[4*i+k];wake=wakes[4*i+k];ident,gen,timer_gen,start,due=map(int,block[1:]);wid,wgen,wtime,seen,elapsed=map(int,wake[1:6]);
            if not(block[0]==wake[0]==kind and ident==wid==identity and gen==wgen==k+1 and timer_gen==wtime and start<due<=seen and elapsed==seen-start and measured[k]>=minimum and wake[6]==result):raise ValueError('cross-service generation or real monotonic/result mismatch')
            if kind=='SLEEP' and due-start!=minimum:raise ValueError('Sleep relative deadline changed')
            irq_elapsed.append(elapsed)
        report.append(f'actual owner={identity} WaitSet/Sleep generations=1/2/3/4, ready returns=1/0/0, guest_elapsed={measured} irq_elapsed={irq_elapsed} job_ns={total}')
    if '[ARM-APP-FAIL]' in serial or '[ARM-APP-ABORT]' in serial:raise ValueError('unexpected abort')
    return report

if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__);p.add_argument('serial',type=Path);args=p.parse_args();print('\n'.join(verify(args.serial.read_text())))
