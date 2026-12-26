#!/usr/bin/env python3
"""Verify native v2 allocation admission on a private test disk."""
import argparse
import json
from pathlib import Path
import struct
import sys
import zlib
TOOLS=Path(__file__).resolve().parents[2]
sys.path.insert(0,str(TOOLS))
from test_dunitfs_recovery import drive_samples,regular_image
from test_installed_disk_root import digest


def read_v2(disk,part):
    start,n=part
    with disk.open("rb") as f:
        f.seek(start*512)
        head=f.read(512)
        other=f.read(512)
        if head!=other or head[:8]!=b"DUNITFS2" or len(head)!=512 or zlib.crc32(head[:-4])!=struct.unpack_from("<I",head,508)[0]:
            raise ValueError("bad mirrored v2 headers")
        generation,active=struct.unpack_from("<QI",head,24)
        blocks,=struct.unpack_from("<Q",head,16)
        bitmap,slot_blocks=struct.unpack_from("<II",head,44)
        first,second,base=struct.unpack_from("<QQQ",head,64)
        if blocks!=n or active not in (0,1) or first!=2 or second!=first+slot_blocks or base!=second+slot_blocks or base>=n:
            raise ValueError("bad v2 geometry")
        f.seek((start+(first,second)[active])*512)
        slot=f.read(slot_blocks*512)
        if len(slot)!=slot_blocks*512 or zlib.crc32(slot)!=struct.unpack_from("<I",head,88)[0]:
            raise ValueError("bad active v2 slot")
        files={}
        dirs=set()
        for i in range(bitmap*512,len(slot),256):
            record=slot[i:i+256]
            if not record[0]: continue
            if zlib.crc32(record[:-4])!=struct.unpack_from("<I",record,252)[0]:
                raise ValueError("bad v2 record CRC")
            name=record[132:132+struct.unpack_from("<H",record,128)[0]].decode("ascii")
            file_size,=struct.unpack_from("<Q",record,8)
            if record[1]==2 and record[4]==0 and file_size==0:
                if name in dirs: raise ValueError("duplicate fixture directory")
                dirs.add(name)
                continue
            if record[1]!=1 or record[4]!=1:
                raise ValueError("unexpected v2 fixture file")
            sector,count=struct.unpack_from("<QQ",record,32)
            if name in files or file_size!=8 or count!=1 or not base<=sector<n:
                raise ValueError("unexpected v2 fixture extent")
            f.seek((start+sector)*512)
            files[name]={"sector":start+sector,"allocated":bool(slot[sector//8] & (1<<(sector%8))),"data":f.read(8).decode("ascii")}
    if dirs!={"app","assets","dev","persist","system","tmp"}: raise ValueError("unexpected fixture directories")
    return head,slot,generation,active,files


def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("--fixture-dir",type=Path,required=True)
    p.add_argument("--disk",type=Path,required=True)
    p.add_argument("--stats",type=Path,required=True)
    p.add_argument("--mode",choices=["before","safe","clean"],required=True)
    p.add_argument("--evidence-dir",type=Path,required=True)
    args=p.parse_args()
    seed=args.fixture_dir/("seed.img" if args.mode=="clean" else "corrupt.img")
    regular_image(seed); regular_image(args.disk)
    if args.disk.resolve()==seed.resolve(): raise ValueError("never test directly on seed")
    layout=json.loads((args.fixture_dir/"layout.json").read_text())
    part=tuple(layout["partitions"]["2"])
    sector=layout["sentinel_sector"]
    oldhead,oldslot,oldgen,oldactive,old=read_v2(seed,part)
    head,slot,gen,active,files=read_v2(args.disk,part)
    counters=("wr_operations","wr_bytes","failed_wr_operations","flush_operations")
    before,after=drive_samples(args.stats,"device","dunitboot",counters)
    delta={k:after[k]-before[k] for k in counters}
    assert old=={"sentinel.bin":{"sector":sector,"allocated":args.mode=="clean","data":"ORIGINAL"}}
    assert delta["failed_wr_operations"]==0
    if args.mode=="safe":
        assert files==old and oldhead==head and oldslot==slot and (oldgen,oldactive)==(gen,active)
        assert digest(seed,part)==digest(args.disk,part),"readonly salvage changed partition bytes"
        assert delta==dict.fromkeys(counters,0),"readonly salvage made block writes/flushes"
    else:
        assert gen==oldgen+2 and active==oldactive and delta["wr_operations"]>0
        assert files=={
            "sentinel.bin":{"sector":sector,"allocated":True,"data":"NEW-DATA" if args.mode=="before" else "ORIGINAL"},
            "new-file.bin":{"sector":sector if args.mode=="before" else sector+1,"allocated":True,"data":"NEW-DATA"},
        },"unexpected real allocation/data"
    args.evidence_dir.mkdir(parents=True,exist_ok=False)
    (args.evidence_dir/"old-headers.bin").write_bytes(oldhead*2)
    (args.evidence_dir/"old-slot.bin").write_bytes(oldslot)
    (args.evidence_dir/"headers.bin").write_bytes(head*2)
    (args.evidence_dir/"slot.bin").write_bytes(slot)
    with args.disk.open("rb") as f:
        f.seek(sector*512)
        (args.evidence_dir/"payload-sectors.bin").write_bytes(f.read(1024))
    report={"mode":args.mode,"before":old,"after":files,"generation":gen,"slot":active,
            "mirror_crc_valid":True,"transport_delta":delta,
            "partition_before_sha256":digest(seed,part).hex(),"partition_after_sha256":digest(args.disk,part).hex()}
    (args.evidence_dir/"report.json").write_text(json.dumps(report,indent=2)+"\n")
    print(json.dumps(report,indent=2))

if __name__=="__main__": main()
