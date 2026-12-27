#!/usr/bin/env python3
"""Validate actual selected app output, matching real task/clock observations."""
import argparse
import json
from pathlib import Path
import re

SGR = re.compile(r"\x1b\[[0-9;]*m")
FIELDS = re.compile(r"\x1b\[1;36m([^\x1b\n]+)\x1b\[0m: \x1b\[97m([^\x1b\n]*)\x1b\[0m")

def verify(serial):
    owner = re.findall(r"^\[ARM-APP-OWNER\] retired id=(\d+) Exit\(0\) getpid_calls=1;", serial, re.M)
    assert len(owner) == 1 and int(owner[0]) > 0, "missing actual retired task"
    captures = re.findall(r"^\[ARM-APP-CAPTURE\] (stdout|stderr) bytes=(\d+) hex=([0-9a-f]*)$", serial, re.M)
    assert [item[0] for item in captures] == ["stdout", "stderr"], "ambiguous output capture"
    stdout, stderr = [bytes.fromhex(item[2]) for item in captures]
    assert len(stdout) == int(captures[0][1]) and 0 < len(stdout) <= 16*1024
    assert len(stderr) == int(captures[1][1]) == 0
    text = stdout.decode("utf-8")
    fields = FIELDS.findall(text)
    assert len(fields) == len(set(k for k, _ in fields)), "duplicate labels"
    facts = dict(fields)
    assert set(facts) == {"System stats", "Uptime", "PID", "CWD"}, "missing or fabricated diagnostic facts"
    assert facts["System stats"] == "unavailable"
    assert facts["PID"] == owner[0] and facts["CWD"] == "/"
    uptime = re.fullmatch(r"(?:(\d+)h )?(?:(\d+)m )?(\d+)s", facts["Uptime"])
    assert uptime, "invalid uptime"
    h,m,s = (int(value or "0") for value in uptime.groups())
    seconds = (h*60+m)*60+s
    clock = re.findall(r"^\[ARM-APP-DIAGNOSTIC-CLOCK\] before_ns=(\d+) after_ns=(\d+)$", serial,re.M)
    assert len(clock) == 1
    before, after = map(int, clock[0])
    assert 0 <= before//10**9 <= seconds <= after//10**9 and before <= after, "stdout clock differs from kernel observation"
    summary = re.findall(r"^\[Green Tea\] ARM private VFS diagnostic: image=/app/dufetch bytes=(\d+) argc=1 mapped_heap=(\d+) bytes=(\d+) reads=0 writes=(\d+) stats_ENOSYS=1 framebuffer_ENOSYS=1 monotonic=1 pid=1 cwd=1 unexpected=0 Exit\(0\); actual root and streams reclaimed; returns=(\d+) resumes=(\d+)$",serial,re.M)
    assert len(summary) == 1
    image,maps,heap,writes,returns,resumes = map(int,summary[0])
    assert min(image,maps,heap,writes) > 0 and returns == resumes+1 and returns <= 128
    assert "[ARM-APP-PMM] root frames reclaimed;" in serial
    assert "[ARM-APP-FD] common descriptor table: 3 authentic slot bindings retired;" in serial
    assert "[ARM-APP-FAIL]" not in serial
    return {"pid":int(owner[0]),"uptime_seconds":seconds,"before_ns":before,"after_ns":after,
            "stdout_bytes":len(stdout),"writes":writes,"returns":returns,"resumes":resumes,"facts":facts}, stdout, SGR.sub("", text)

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("serial", type=Path)
    parser.add_argument("--out-dir", required=True, type=Path)
    args=parser.parse_args()
    receipt,stdout,text=verify(args.serial.read_text())
    args.out_dir.mkdir(parents=True,exist_ok=True)
    (args.out_dir/"dufetch.stdout").write_bytes(stdout)
    (args.out_dir/"dufetch.txt").write_text(text)
    (args.out_dir/"receipt.json").write_text(json.dumps(receipt,indent=2)+"\n")
    print("[ARM-DUFETCH] actual native stdout, PID, CWD, clock and resource retirement verified")

if __name__ == "__main__":
    main()
