#!/usr/bin/env python3
"""Compare real native child/parent byte captures and wait result to the registry."""
import argparse
from pathlib import Path
import re

def verify(serial):
    ready=re.findall(r"^\[ARM-WAIT-OWNER\] prepared parent=(\d+) child=(\d+) roots=(0x[0-9a-f]+)/(0x[0-9a-f]+)$",serial,re.M)
    if len(ready)!=1:
        raise ValueError("one parent/child admission pair required")
    p,c=map(int,ready[0][:2])
    if not (0<p<c and ready[0][2]!=ready[0][3]):
        raise ValueError("independent owner identities and root required")
    exits=re.findall(r"^\[ARM-WAIT-OWNER\] retired id=(\d+) role=(child|parent) Exit\((\d+)\); actual root/frame/streams/cwd released, status retained$",serial,re.M)
    if exits!=[(str(c),"child","37"),(str(p),"parent","0")]:
        raise ValueError("actual terminal results or retirement order mismatch")
    fault=re.findall(r"^\[ARM-WAIT-EFAULT\] parent=(\d+) child=(\d+) terminal result retained$",serial,re.M)
    if not fault or any(x!=(str(p),str(c)) for x in fault):
        raise ValueError("an invalid status destination must retain exact terminal child result")
    results=re.findall(r"^\[ARM-WAIT-RESULT\] parent=(\d+) child=(\d+) kind=0 code=37; copied checked status before exact consume$",serial,re.M)
    if results!=[(str(p),str(c))]:
        raise ValueError("exact one-shot current parent result required")
    captures=re.findall(r"^\[ARM-APP-CAPTURE\] stdout bytes=(13|25) hex=([0-9a-f]+)$",serial,re.M)
    errors=re.findall(r"^\[ARM-APP-CAPTURE\] stderr bytes=0 hex=$",serial,re.M)
    expected=[b"CHLD"+c.to_bytes(4,"little")+b"wait!",b"PARN"+p.to_bytes(4,"little")+c.to_bytes(4,"little")+(0).to_bytes(4,"little")+(37).to_bytes(4,"little")+b"wait!"]
    if len(captures)!=2 or len(errors)!=2 or [bytes.fromhex(x[1]) for x in captures]!=expected:
        raise ValueError("actual guest returned ID/status bytes differ from selected owner results")
    final=re.findall(r"^\[Green Tea\] ARM private child wait: ids=(\d+)/(\d+) EAGAIN=(\d+) ECHILD=(\d+)/(\d+) EFAULT=(\d+) retained=(\d+) exact consumed=1 status=0/37; actual owner resources reclaimed, no Spawn or scheduler$",serial,re.M)
    if len(final)!=1 or tuple(map(int,final[0][:2]))!=(p,c):
        raise ValueError("complete private wait retirement marker missing")
    _,_,pending,parent_missing,child_missing,invalid,retained=map(int,final[0])
    if not(pending>=1 and parent_missing>=3 and child_missing>=1 and invalid>=1 and retained>=1):
        raise ValueError("missing actual negative status/authority cases")
    # Child backing retirement, invalid output and valid one-shot consume
    # must occur in that order; parent exit follows actual reaping.
    child_at=serial.index(f"[ARM-WAIT-OWNER] retired id={c} role=child")
    fault_at=serial.index(f"[ARM-WAIT-EFAULT] parent={p} child={c}")
    consume_at=serial.index(f"[ARM-WAIT-RESULT] parent={p} child={c}")
    parent_at=serial.index(f"[ARM-WAIT-OWNER] retired id={p} role=parent")
    if not child_at<fault_at<consume_at<parent_at:
        raise ValueError("terminal lifetime/copy/consume order mismatch")
    return p,c,ready[0][2:],final[0][2:]

def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("serial",type=Path)
    p,c,roots,negative=verify(parser.parse_args().serial.read_text())
    print(f"ARM actual parent={p} child={c} roots={roots} wait negatives={negative}; child status=0/37 copied exactly, retired once")

if __name__=="__main__":
    main()
