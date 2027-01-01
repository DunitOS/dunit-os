#!/usr/bin/env python3
"""Actual isolated package download, install, rejection and protected boot."""
import argparse
import json
from pathlib import Path
import subprocess
import sys
import tempfile
from pbc_network_fixture import generate, BUNDLE_SIZE
from pack_pbc_network_fixture import build
from pack_protected_installer import build as build_protected, make_live_iso, MIB
from test_protected_installer import expect_disk, manifest, run_case, VERIFIED, COMMITTED, SUCCESS, PREVIEW

ROOT=Path(__file__).resolve().parents[1]
FETCH=f"[PBC-FETCH] HTTPS verified {BUNDLE_SIZE} bytes"
VERIFY="[PBC-NET] independently pinned bundle verified: 4 files, 274258 bytes"
INSTALL="[PBC-LIVE] network bundle installed: bzip2, 4 files, 274258 bytes"
GOOD="[PBC-LIVE-NET] real TLS download, independent package verification, volatile install and compression roundtrip PASS"
REFUSED="[PBC-LIVE-NET] rejected response left no inbox or package store PASS"
COMMON=["[BOOT] firmware=UEFI","[NETD] DHCP bound 192.0.2.12","[PBC-FETCH] outbound capability only"]
FATAL=["[PANIC]","[USER-FAULT]","[DUNITFS] auto-mounted"]


def boot_manifest(fixture,mode):
    good=mode=="good";ready=GOOD if good else REFUSED
    required=[*COMMON,"[GUI] launching /app/init","[PBC-LIVE-NET] ordinary witness system-control denied",ready]
    forbidden=FATAL.copy()
    if good:
        required += [FETCH,VERIFY,INSTALL,"Version 1.0.8"]
        forbidden += ["[PBC-FETCH] refused","[PBC-NET] refused"]
    else:
        refusal={"corrupt":"[PBC-FETCH] response identity, size or digest refused",
                 "redirect":"[PBC-FETCH] refused: too many HTTP redirects"}[mode]
        required += [refusal,"[INIT] pbc-fetcher: exited code=1 (failure)","[PBC-NET] refused"]
        forbidden += [FETCH,INSTALL]
    return {"run":{"net_pbc_https":{"fixture":str(fixture),"mode":mode},"ready_marker":ready},"required":required,"forbidden":forbidden}


def verify_wire(run,mode):
    data=json.loads((run/"net-peer.json").read_text())
    assert data["ok"] and data["mode"]==mode
    assert set(data["stages"])=={"dhcp","dns","tls","request","response_acked"}
    assert data["acd_probes"]==3 and data["acd_announcements"]==2
    if mode!="redirect":assert data["http_response_bytes"]>BUNDLE_SIZE


def live(work,iso,fixture,mode,accel):
    run=work/("live-"+mode);run.mkdir()
    markers=run/"markers.json";markers.write_text(json.dumps(boot_manifest(fixture,mode),indent=2)+"\n")
    args=[sys.executable,str(ROOT/'tools/qemu_test.py'),'--iso',str(iso),'--uefi','--accel',accel,'--cpus','2','--mem','512M','--qmp-transport','stdio','--timeout','220','--boot-timeout','180','--cmd-timeout','45','--markers-file',str(markers),'--workdir',str(run),'--json']
    with (run/'result.json').open('w') as out,(run/'harness.stderr').open('w') as err:subprocess.run(args,cwd=ROOT,stdout=out,stderr=err,check=True)
    assert json.loads((run/'result.json').read_text())["ok"]
    verify_wire(run,mode)
    if mode!='good':
        serial=(run/'qemu-serial.log').read_text(errors='replace')
        assert 0<=serial.find('[INIT] pbc-fetcher: exited code=1 (failure)')<serial.find(REFUSED)


def installed(work,stock,fixture,accel):
    bundle=work/'protected';build_protected(ROOT,stock,bundle,network_v1=True,fetch_fixture=fixture);iso=make_live_iso(ROOT,bundle)
    with (work/'whole.img').open('xb') as f:f.truncate(512*MIB)
    plan,apply="install.dunit nvme0n1 --plan-whole","install.dunit nvme0n1 --apply-whole --yes"
    run_case(work,iso,'whole','apply',manifest([plan,apply],{plan:[PREVIEW],apply:[VERIFIED,COMMITTED,SUCCESS]},[PREVIEW,VERIFIED,COMMITTED,SUCCESS],["Persistent filesystem mounted at /persist"]),accel)
    expect_disk(work,'whole',bundle,True)
    check="exec /system/bin/pbc --verify-network-bundle";deny="touch /var/pbc/denied";fsck="exec /system/bin/fsck_dunit"
    denied="touch: /var/pbc/denied: EACCES";clean="[fsck.dunit] verdict=clean"
    data=manifest([check,deny,fsck],{check:[VERIFY],deny:[denied],fsck:[clean]},[*COMMON,FETCH,VERIFY,denied,clean],["[PBC-FETCH] refused","[PBC-NET] refused",COMMITTED])
    data['run'].update(net_pbc_https={"fixture":str(fixture),"mode":"good"},ready_marker=FETCH,actions=[{"type_text":"exit"},{"wait_marker":"[INSTALLED-SESSION] stopped pid=","timeout":30}])
    run_case(work,iso,'whole','installed-https',data,accel,installed=True)
    verify_wire(work/'installed-https-run','good');expect_disk(work,'whole',bundle,False)


if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('--stock',type=Path,required=True);p.add_argument('--stage',type=Path,required=True);p.add_argument('--review',type=Path,required=True)
    p.add_argument('--workdir',type=Path,default=ROOT/'build/pbc-network');p.add_argument('--accel',choices=('tcg','kvm'),default='tcg');p.add_argument('--lanes',nargs='+',choices=('good','corrupt','redirect','installed'),default=['good','corrupt','redirect','installed']);a=p.parse_args()
    a.workdir.mkdir(parents=True,exist_ok=True);work=Path(tempfile.mkdtemp(prefix='pbc-network-',dir=a.workdir.resolve()))
    fixture=work/'fixture';generate(a.stage,a.review,fixture)
    good=work/'live-good.iso';bad=work/'live-negative.iso';stock=a.stock.resolve(strict=True)
    if 'good' in a.lanes:build(stock,fixture,good)
    if any(v in a.lanes for v in ('corrupt','redirect')):build(stock,fixture,bad,negative=True)
    for mode in ('good','corrupt','redirect'):
        if mode in a.lanes:live(work,good if mode=='good' else bad,fixture,mode,a.accel)
    if 'installed' in a.lanes:installed(work,stock,fixture,a.accel)
    print('[PBC-NET] selected isolated network checks passed:', ','.join(a.lanes))
