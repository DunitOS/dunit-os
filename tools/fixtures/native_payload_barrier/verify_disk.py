#!/usr/bin/env python3
"""Verify native fixture's actual QMP transport ordering and offline Data bytes."""
import argparse
import json
from pathlib import Path
import sys
TOOLS=Path(__file__).resolve().parents[2]
sys.path.insert(0,str(TOOLS))
from test_dunitfs_recovery import headers, assert_slot_crc, drive_samples, regular_image
from test_installed_disk_root import digest


def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("--fixture-dir",type=Path,required=True)
    p.add_argument("--disk",type=Path,required=True)
    p.add_argument("--stats",type=Path,required=True)
    p.add_argument("--mode",choices=["fsync","close","clean","success"],required=True)
    p.add_argument("--evidence-dir",type=Path,required=True)
    args=p.parse_args()
    seed=args.fixture_dir/"seed.img"
    regular_image(seed); regular_image(args.disk)
    if args.disk.resolve()==seed.resolve(): raise ValueError("never test on seed")
    layout=json.loads((args.fixture_dir/"layout.json").read_text())
    data=tuple(layout["partitions"]["3"])
    system=tuple(layout["partitions"]["2"])
    payload=layout["payload_sector"]
    fault=args.mode in ("fsync","close")
    meta_keys=("wr_operations","wr_bytes","failed_wr_operations","flush_operations","failed_flush_operations","invalid_flush_operations")
    selector,name=("node-name","dunit-fault") if fault else ("device","dunitboot")
    before,after=drive_samples(args.stats,selector,name,meta_keys)
    delta={k:after[k]-before[k] for k in meta_keys}
    old=headers(seed,data)
    new=headers(args.disk,data)
    assert new[0]==new[1], "Data mirror differs"
    for head in new: assert_slot_crc(args.disk,data,head)
    assert digest(seed,system)==digest(args.disk,system), "immutable System changed"
    # The old metadata slot is never overwritten by the tested operation.
    assert digest(seed,old[0].bounds(data))==digest(args.disk,old[0].bounds(data)), "published predecessor modified"
    with args.disk.open("rb") as f:
        f.seek(payload*512)
        content=f.read(1024)
        f.seek(new[0].bounds(data)[0]*512)
        active=f.read(new[0].slot_blocks*512)
    expected=b"A"*511+(b"XA" if fault else b"XY" if args.mode=="success" else b"AA")+b"A"*511
    assert content==expected, "unexpected actual payload"
    assert delta["failed_flush_operations"]==delta["invalid_flush_operations"]==0, "flush transport failure"
    assert delta["failed_wr_operations"]==int(fault), "wrong write error count"
    if args.mode=="success":
        assert new[0].generation==old[0].generation+1 and new[0].active!=old[0].active, "wrong successful publication"
        expected_flushes=3
    else:
        assert old==new,"payload-only operation changed metadata generation"
        assert delta["wr_operations"]==int(fault) and delta["wr_bytes"]==512*int(fault), "unexpected metadata/payload writes"
        expected_flushes=int(fault)
    args.evidence_dir.mkdir(parents=True,exist_ok=False)
    (args.evidence_dir/"headers.bin").write_bytes(new[0].raw+new[1].raw)
    (args.evidence_dir/"active-slot.bin").write_bytes(active)
    (args.evidence_dir/"payload.bin").write_bytes(content)
    report={"mode":args.mode,"before":before,"after":after,"delta":delta,
            "generation":new[0].generation,"active":new[0].active,
            "payload_sector":payload,"expected_flushes":expected_flushes,
            "ordering_verified":delta["flush_operations"]==expected_flushes}
    (args.evidence_dir/"report.json").write_text(json.dumps(report,indent=2)+"\n")
    print(json.dumps(report,indent=2))
    assert report["ordering_verified"],"missing or unexpected actual payload barrier"

if __name__=="__main__": main()
