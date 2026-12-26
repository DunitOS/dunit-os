#!/usr/bin/env python3
"""Verify same-ELF before ENOSYS and after exact local Poll/WaitSet/Sleep ownership."""
import argparse
from pathlib import Path
import re
import struct

def verify(serial,before=False):
    owners=re.findall(r"^\[ARM-APP-OWNER\] prepared id=(\d+) TTBR0=(0x[0-9a-f]+) image=/app/registered_poll$",serial,re.M)
    if before:
        captures=re.findall(r"^\[ARM-APP-CAPTURE\] stdout bytes=22 hex=([0-9a-f]+)$",serial,re.M)
        if len(owners)!=1 or len(captures)!=1:raise ValueError('missing actual prior owner/capture')
        tag,identity,ret,inp=struct.unpack('<4sIq6s',bytes.fromhex(captures[0]))
        if not(tag==b'B4PL' and identity==int(owners[0][0]) and ret==-38 and inp==b'stdin!' and '[ARM-APP-FAIL] incomplete runtime behavior: Exit(0) unsupported=1 maps=1 reads=1 writes=1' in serial):raise ValueError('actual prior ENOSYS not proved')
        if '[ARM-APP-POLL]' in serial or '[ARM-APP-POLL-SUMMARY]' in serial or '[Green Tea] ARM private VFS static application:' in serial:raise ValueError('unimplemented prior service cannot claim native success')
        return [f'actual prior owner={identity} raw Poll returned ENOSYS={ret}; expected unsupported qualification, no Poll success']
    exits=re.findall(r"^\[ARM-APP-OWNER\] retired id=(\d+) Exit\(0\) getpid_calls=2; actual root/frame/streams/cwd retired, one-shot result$",serial,re.M)
    polls=re.findall(r"^\[ARM-APP-POLL-SUMMARY\] id=(\d+) immediate=7 blocked=2 wakes=2 rejected=7 IRQs=2; exact local descriptor array, no Process$",serial,re.M)
    waits=re.findall(r"^\[ARM-APP-WAITSET-SUMMARY\] id=(\d+) immediate=0 blocked=1 wakes=1 rejected=0 IRQs=1; private local descriptors/timer, no Process$",serial,re.M)
    sleeps=re.findall(r"^\[ARM-APP-SLEEP-SUMMARY\] id=(\d+) zero=0 blocked=1 wakes=1 rejected=0 IRQs=1; actual owner transitions, no scheduler$",serial,re.M)
    grants=re.findall(r"^\[ARM-APP-GRANT\] actual file opens=2 explicit closes=1 reclaimed=1 reused=1; pinned backend anchor retired, no global FD authority$",serial,re.M)
    captures=re.findall(r"^\[ARM-APP-CAPTURE\] stdout bytes=62 hex=([0-9a-f]+)$",serial,re.M)
    timers=re.findall(r"^\[ARM-APP-TIMER\] entries=(\d+) max_entry_observed_ns=(\d+) job_elapsed_ns=(\d+) entry_budget_ns=250000000 job_budget_ns=8000000000$",serial,re.M)
    blocks=re.findall(r"^\[ARM-APP-(POLL|WAITSET|SLEEP)\] blocked id=(\d+) generation=(\d+) timer_generation=(\d+)(?: requested_ms=30)? start=(\d+) due=(\d+)$",serial,re.M)
    wakes=re.findall(r"^\[ARM-APP-(POLL|WAITSET|SLEEP)\] woke id=(\d+) generation=(\d+) timer_generation=(\d+) observed=(\d+) elapsed_ns=(\d+)(?: result=(-?\d+))?; (?:exact array checked copy before Ready, actual GIC ACK/EOI|exact snapshot checked result/copy before Ready, actual GIC ACK/EOI|actual GIC ACK/EOI, stale/duplicate wake rejected)$",serial,re.M)
    peer=re.findall(r"^\[ARM-APP-PEER\] same registry retired independently: first=(\d+) second=(\d+), distinct kernel identities$",serial,re.M)
    if not(len(owners)==len(exits)==len(polls)==len(waits)==len(sleeps)==len(grants)==len(captures)==len(timers)==2 and len(blocks)==len(wakes)==8 and len(peer)==1):raise ValueError('missing actual owner/poll/sleep/waitset witness')
    ids=[int(x[0]) for x in owners]
    if not(0<ids[0]<ids[1] and list(map(int,exits))==list(map(int,polls))==list(map(int,waits))==list(map(int,sleeps))==list(map(int,peer[0]))==ids):raise ValueError('owner identities and exact retirement mismatch')
    report=[]
    for i,identity in enumerate(ids):
        tag,actual,a,b,c,d,data,inp=struct.unpack('<4sIQQQQ16s6s',bytes.fromhex(captures[i]));measured=(a,b,c,d);entries,largest,total=map(int,timers[i]);irq_elapsed=[]
        if not(tag==b'POLL' and actual==identity and data==b'0123456789ABCDEF' and inp==b'stdin!' and 0<entries<=128 and largest>0 and sum(measured)<=total<8_000_000_000):raise ValueError('actual data/capture/finite job mismatch')
        for k,(kind,minimum,result) in enumerate(zip(('POLL','WAITSET','SLEEP','POLL'),(120_000_000,100_000_000,30_000_000,100_000_000),('0','1','','0'))):
            block=blocks[4*i+k];wake=wakes[4*i+k];ident,gen,timer_gen,start,due=map(int,block[1:]);wid,wgen,wtime,seen,elapsed=map(int,wake[1:6]);
            if not(block[0]==wake[0]==kind and ident==wid==identity and gen==wgen==k+1 and timer_gen==wtime and start<due<=seen and elapsed==seen-start and measured[k]>=minimum and wake[6]==result):raise ValueError('cross-service generation or real monotonic/result mismatch')
            if kind=='SLEEP' and due-start!=minimum:raise ValueError('Sleep relative deadline changed')
            irq_elapsed.append(elapsed)
        report.append(f'actual owner={identity} Poll/WaitSet/Sleep/Poll gens=1/2/3/4, results=0/1/0/0, guest_elapsed={measured} irq_elapsed={irq_elapsed} job_ns={total}; exact input/file/FD')
    if '[ARM-APP-FAIL]' in serial or '[ARM-APP-ABORT]' in serial:raise ValueError('unexpected abort')
    return report

if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__);p.add_argument('serial',type=Path);p.add_argument('--before',action='store_true');args=p.parse_args();print('\n'.join(verify(args.serial.read_text(),args.before)))
