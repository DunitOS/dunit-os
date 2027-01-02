#!/usr/bin/env python3
"""Actual installed protected Minimal operator DSH: read-only discovery, no mutation.
The normal protected installer writes only a fresh disposable NVMe image in QEMU.
"""
import argparse
from pathlib import Path
import tempfile
from pack_protected_installer import build as build_protected,make_live_iso,MIB
from test_protected_installer import expect_disk,manifest,run_case,VERIFIED,COMMITTED,SUCCESS,PREVIEW
from test_pbc_installed_package import offline,data_paths,CTRL,FSCK,CLEAN,STOP,EXIT
from pbc_protected_discovery import DISCOVERY_COMMANDS,DISCOVERY_WAITS,DISCOVERY_MARKERS,verify_discovery

ROOT=Path(__file__).resolve().parents[1]
SOURCE="pbc -i bzip2"
REFUSED="installed source compiler context not provisioned; no binary fallback"
READY="[INIT] installed-system-v1: managed terminal spawned pid="

def test(work,stock,accel):
    bundle=work/"protected"
    build_protected(ROOT,stock,bundle)
    iso=make_live_iso(ROOT,bundle)
    disk=work/"whole.img"
    with disk.open("xb") as f:f.truncate(512*MIB)
    plan,apply="install.dunit nvme0n1 --plan-whole","install.dunit nvme0n1 --apply-whole --yes"
    run_case(work,iso,"whole","apply",
             manifest([plan,apply],{plan:[PREVIEW],apply:[VERIFIED,COMMITTED,SUCCESS]},
                      [PREVIEW,VERIFIED,COMMITTED,SUCCESS],["Persistent filesystem mounted at /persist"]),
             accel)
    expect_disk(work,"whole",bundle,True)
    data=manifest([*DISCOVERY_COMMANDS,SOURCE,FSCK,EXIT],
                  DISCOVERY_WAITS|{SOURCE:[REFUSED],FSCK:[CLEAN],EXIT:[STOP]},
                  [READY,*DISCOVERY_MARKERS,REFUSED,CLEAN,STOP],
                  ["[PANIC]","[USER-FAULT]","[PBC-GEN] new empty control",
                   "[PBC-MANAGED] protected candidate","[PBC-FETCH]","pbc: use -i "])
    data["run"]["ready_marker"]=READY
    offline(work,disk,"discovery",data,accel)
    verify_discovery((work/"discovery-run"/"qemu-serial.full.log").read_text(errors="replace"))
    expect_disk(work,"whole",bundle,False)
    assert CTRL not in data_paths(disk)
    assert not any(path.startswith("var/pbc/") for path in data_paths(disk))
    print("[PBC-INSTALLED-DISCOVERY] actual private operator shell ordinary discovery and fail-closed source request PASS")

if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("--stock",type=Path,required=True)
    p.add_argument("--workdir",type=Path,default=ROOT/"build/pbc-installed-discovery")
    p.add_argument("--accel",choices=("kvm","tcg"),default="tcg")
    args=p.parse_args()
    args.workdir.mkdir(parents=True,exist_ok=True)
    test(Path(tempfile.mkdtemp(prefix="pbc-discovery-",dir=args.workdir.resolve())),args.stock.resolve(),args.accel)
