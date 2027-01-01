#!/usr/bin/env python3
"""Seed a NEW installed V3 fixture with two distinct inert generations and known journal cases.

Run only on fresh private image from native_pbc/make_installed_fixture.py,
before any guest boot. Preseeded pending cases exercise reconciliation logic,
not actual torn writes or power loss.
"""
import argparse
import hashlib
import json
from pathlib import Path
import sys
TOOLS = Path(__file__).resolve().parents[2]
sys.path.insert(0,str(TOOLS))
from install_disk import format_dunitfs, capture_gpt
from test_installed_disk_root import digest
from test_dunitfs_recovery import headers, assert_slot_crc, regular_image
from make_installed_fixture import markers

def sha(data):
    return hashlib.sha256(data).hexdigest()

def canonical(value):
    return (json.dumps(value, sort_keys=True, separators=(",",":")) + "\n").encode()

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("fixture",type=Path)
    args = parser.parse_args()
    root = args.fixture.resolve()
    baseline = json.loads((root/"baseline.json").read_text())
    ranges = {int(k):tuple(v) for k,v in baseline["ranges"].items()}
    disk = root/"installed.img"
    regular_image(disk)
    if (root/"generations-baseline.json").exists():
        raise ValueError("use a fresh never-booted installed fixture")
    capture_gpt(disk,ranges)
    for i,key in [(1,"esp_sha256"),(2,"system_sha256"),(3,"data_sha256")]:
        if digest(disk,ranges[i]).hex()!=baseline[key]:
            raise ValueError("fixture differs from its pristine seed")
    seed,mirror = headers(disk,ranges[3])
    if seed!=mirror or seed.generation!=1:
        raise ValueError("expected pristine V3 Data")
    entries={}
    pins={}
    def stage(name,payload,alter=False):
        review = canonical({"format":1,"kind":"offline-stage-review","target":"x86_64",
            "plan_sha256":"1"*64,"sdk_sha256":"2"*64,"abi_sha256":"3"*64,
            "packages":[{"name":"demo","files":[{"path":"app/demo.data","size":len(payload),
                    "sha256":sha(payload),"executable":False}]}]})
        pins[name]=sha(review)
        prefix="/pbc-stage-"+name
        entries[prefix+"/review.json"]=review
        entries[prefix+"/packages/demo/app/demo.data"]=(
            bytes([payload[0]^1])+payload[1:] if alter else payload)
    stage("a",b"old inert candidate\n")
    stage("b",b"new inert candidate\n")
    stage("unused",b"never selected\n")
    stage("tampered",b"old inert candidate\n",alter=True)
    def record(seq,action,leaf,pin,previous):
        return f"PBC-GENERATION-1\n{seq:06d}\n{action}\npbc-stage-{leaf}\n{pin}\n{previous}\n".encode()
    one=record(1,"select","a",pins["a"],"none"); h1=sha(one)
    two=record(2,"select","b",pins["b"],h1); h2=sha(two)
    three=record(3,"rollback","a",pins["a"],h2); h3=sha(three)
    # Separate seeded controls so each negative/recovery has exact scope.
    for control in ("collision","pending","retained","partial"):
        entries[f"/pbc-generations-{control}/commit-000001"]=one
    entries["/pbc-generations-pending/pending-000002"]=two
    entries["/pbc-generations-partial/pending-000002"]=b"PBC-GENERATION-1\n"
    entries["/pbc-generations-tamper/commit-000001"]=record(1,"select","a",pins["b"],"none")
    format_dunitfs(disk,*ranges[3],entries,version=3,directories=())
    if digest(disk,ranges[2]).hex()!=baseline["system_sha256"] or digest(disk,ranges[1]).hex()!=baseline["esp_sha256"]:
        raise ValueError("fixture preparation changed System/ESP")
    first,mirror=headers(disk,ranges[3])
    if first!=mirror or first.generation!=1:
        raise ValueError("unexpected generation fixture seed")
    assert_slot_crc(disk,ranges[3],first)
    baseline["data_sha256"]=digest(disk,ranges[3]).hex()
    baseline["generation_heads"]=[h1,h2,h3]
    baseline["candidate_pins"]=pins
    (root/"generations-baseline.json").write_text(json.dumps(baseline,indent=2)+"\n")

    cases=[]
    c="/persist/pbc-generations-main"
    def control(name):return "/persist/pbc-generations-"+name
    def cand(name):return "/persist/pbc-stage-"+name
    def add(command,marker,code):
        cases.append(("exec /app/pbc "+command,[marker,f"[EXEC] /app/pbc returned code={code}"]))
    def refuse(command,reason):
        add(command,"[PBC-GEN] refused: "+reason,1)
    def selected(name,h):
        return f"[PBC-GEN] selected pbc-stage-{name} head={h}; record synced/read back; no OS activation"
    def current(name,h):
        return f"[PBC-GEN] current pbc-stage-{name} head={h}; bytes verified only"
    def select(cmd,ctrl,name,pin,head):
        return f"--{cmd} {ctrl} {cand(name)} {pin} {head}"
    def verify(name,size):
        return (f"exec /app/pbc --verify-stage {cand(name)}/packages {cand(name)}/review.json {pins[name]}",
            [f"[PBC] pinned stage bytes verified: 1 files, {size} bytes; no install or ABI/mode claim",
             "[EXEC] /app/pbc returned code=0"])
    fsck=("exec /app/fsck_dunit",["[fsck.dunit] verdict=clean","[EXEC] /app/fsck_dunit returned code=0"])
    add(f"--init-generations {c}","[PBC-GEN] new empty control; trusted head=none",0)
    add(f"--current {c} none","[PBC-GEN] no committed selection; head=none",0)
    refuse(f"--init-generations {control('collision')}","EEXIST")
    add(f"--current {control('collision')} {h1}",current("a",h1),0)
    add(select("activate",c,"a",pins["a"],"none"),selected("a",h1),0)
    refuse(select("activate",c,"b",pins["b"],"f"*64),"trusted generation head mismatch")
    refuse(select("activate",c,"b","f"*64,h1),"manifest pin mismatch")
    refuse(select("activate",c,"tampered",pins["tampered"],h1),"payload digest mismatch")
    refuse(select("rollback",c,"unused",pins["unused"],h1),"selection must be fresh or rollback must reference a prior exact generation")
    add(select("activate",c,"b",pins["b"],h1),selected("b",h2),0)
    refuse(select("rollback",c,"a",pins["b"],h2),"selection must be fresh or rollback must reference a prior exact generation")
    add(select("rollback",c,"a",pins["a"],h2),selected("a",h3),0)
    refuse(f"--current {c} {h2}","trusted generation head mismatch")
    add(f"--current {c} {h3}",current("a",h3),0)
    add(f"--reconcile {c} {h2} {h3}",f"[PBC-GEN] reconciled committed pbc-stage-a head={h3}; no OS activation",0)
    refuse(f"--current {control('pending')} {h1}","pending generation requires explicit reconciliation")
    add(f"--reconcile {control('pending')} {h1} {h2}",selected("b",h2),0)
    add(f"--current {control('pending')} {h2}",current("b",h2),0)
    add(f"--reconcile {control('retained')} {h1} {h2}",f"[PBC-GEN] no new committed record; retained head={h1}",0)
    refuse(f"--reconcile {control('partial')} {h1} {h2}","missing generation sequence")
    refuse(f"--current {control('tamper')} {h1}","trusted generation head mismatch")
    cases.extend([verify("a",len(b"old inert candidate\n")),verify("b",len(b"new inert candidate\n")),fsck])
    if any(len(cmd)>=255 for cmd,_ in cases):raise ValueError("terminal command too long")
    markers(root/"generation-markers.json",cases,"Inert PBC pinned generation selection, actual rollback reselect, recovery cases")
    reopen=[(f"exec /app/pbc --current {c} {h3}",[current("a",h3),"[EXEC] /app/pbc returned code=0"]),
            (f"exec /app/pbc --current {control('pending')} {h2}",[current("b",h2),"[EXEC] /app/pbc returned code=0"]),
            verify("a",len(b"old inert candidate\n")),verify("b",len(b"new inert candidate\n")),fsck]
    markers(root/"generation-reopen-markers.json",reopen,"Same installed V3 disk after orderly QMP quit, pinned rollback persists")
    print(h1,h2,h3,sep="\n")

if __name__=="__main__":
    main()
