#!/usr/bin/env python3
"""Verified first installed package generation and cold offline execution."""
import argparse
import json
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
from pbc_network_fixture import generate
from pack_protected_installer import build as build_protected,make_live_iso,MIB
from test_protected_installer import expect_disk,manifest,run_case,VERIFIED,COMMITTED,SUCCESS,PREVIEW
from fixtures.preserve_install.check_fixture import load_gpt,read

ROOT=Path(__file__).resolve().parents[1]
HEAD='861ff850f8ed34b2ab382197079696df0dc5e1ec00558ae8295eba5d80e05653'
CTRL='var/pbc/pbc-generations-main'
INSTALL='pbc -i bzip2 --binary';SOURCE='pbc -i bzip2';RUN='pbc run bzip2 -h';DUP='pbc  -i bzip2 --binary'
DENY='touch /var/pbc/denied';FSCK='exec /system/bin/fsck_dunit';EXIT='exit'
DONE='pbc: protected transaction completed; no OS activation'
CURRENT='[PBC-GEN] current pbc-stage-bzip2 head='+HEAD
SELECTED='[PBC-GEN] selected pbc-stage-bzip2 head='+HEAD
CLEAN='[fsck.dunit] verdict=clean';DENIED='touch: /var/pbc/denied: EACCES';STOP='[INSTALLED-SESSION] stopped pid='
FETCH='[PBC-FETCH] HTTPS verified 275186 bytes'


def data_paths(disk):
    with disk.open('rb') as f:
        _,entries=load_gpt(f,'primary',disk.stat().st_size//512)
        row=entries[256:384];start,_=struct.unpack_from('<QQ',row,32)
        h=read(f,start,1);assert h[:8]==b'DUNITFS3'
        active,rows,record,bitmap,slot=struct.unpack_from('<IIIII',h,32)
        a,b=struct.unpack_from('<QQ',h,64);raw=read(f,start+(a if active==0 else b)+bitmap,rows*record//512)
        paths=set()
        for at in range(0,len(raw),record):
            node=raw[at:at+record]
            if node[0]:
                n,=struct.unpack_from('<H',node,128);paths.add(node[132:132+n].decode())
        return paths


def offline(work,disk,name,data,accel,cmd_timeout=60):
    mark=work/(name+'-markers.json');mark.write_text(json.dumps(data,indent=2)+'\n')
    args=[sys.executable,str(ROOT/'tools/qemu_test.py'),'--disk',str(disk),'--disk-bus','nvme','--qemu-arg=-nic','--qemu-arg=none','--uefi','--accel',accel,'--cpus','2','--mem','512M','--qmp-transport','stdio','--timeout','180','--boot-timeout','90','--cmd-timeout',str(cmd_timeout),'--markers-file',str(mark),'--workdir',str(work/(name+'-run')),'--json']
    with (work/(name+'-result.json')).open('w') as out,(work/(name+'.stderr')).open('w') as err:subprocess.run(args,cwd=ROOT,stdout=out,stderr=err,check=True)
    assert json.loads((work/(name+'-result.json')).read_text())['ok']


def test(work,stock,stage,review,accel):
    fixture=work/'fixture';generate(stage,review,fixture)
    bundle=work/'protected';build_protected(ROOT,stock,bundle,network_v1=True,fetch_fixture=fixture);iso=make_live_iso(ROOT,bundle)
    disk=work/'whole.img'
    with disk.open('xb') as f:f.truncate(512*MIB)
    plan,apply='install.dunit nvme0n1 --plan-whole','install.dunit nvme0n1 --apply-whole --yes'
    run_case(work,iso,'whole','apply',manifest([plan,apply],{plan:[PREVIEW],apply:[VERIFIED,COMMITTED,SUCCESS]},[PREVIEW,VERIFIED,COMMITTED,SUCCESS],['Persistent filesystem mounted at /persist']),accel)
    expect_disk(work,'whole',bundle,True)
    bad=manifest([INSTALL,FSCK,EXIT],{INSTALL:['[PBC-NET] refused: ENOENT','pbc: ordinary PBC operation refused'],FSCK:[CLEAN],EXIT:[STOP]},['[PBC-NET] refused: ENOENT',CLEAN,STOP],[FETCH,'[PBC-GEN] new empty control',SELECTED])
    bad['run']['ready_marker']='[INIT] installed-system-v1: managed terminal spawned pid='
    offline(work,disk,'unfetched',bad,accel);expect_disk(work,'whole',bundle,False)
    assert CTRL not in data_paths(disk)
    waits={SOURCE:['installed source compiler context not provisioned; no binary fallback'],INSTALL:['[PBC-NET] fresh volatile package input prepared','[PBC-GEN] new empty control','[PBC-MANAGED] protected candidate synced/read back:',SELECTED,DONE],RUN:[CURRENT,'Version 1.0.8',DONE],DUP:['trusted generation head mismatch','pbc: ordinary PBC operation refused'],DENY:[DENIED],FSCK:[CLEAN]}
    data=manifest([SOURCE,INSTALL,RUN,DUP,DENY,FSCK],waits,[FETCH,SELECTED,CURRENT,'Version 1.0.8',DENIED,CLEAN],['[PBC-FETCH] refused'])
    data['run'].update(net_pbc_https={'fixture':str(fixture),'mode':'good'},ready_marker=FETCH,actions=[{'type_text':'exit'},{'wait_marker':STOP,'timeout':30}])
    run_case(work,iso,'whole','first',data,accel,installed=True);expect_disk(work,'whole',bundle,False)
    assert json.loads((work/'first-run/net-peer.json').read_text())['ok'] and CTRL+'/commit-000001' in data_paths(disk)
    current='pbc current '+HEAD
    cold=manifest([RUN,current,DENY,FSCK,EXIT],{RUN:[CURRENT,'Version 1.0.8',DONE],current:[CURRENT,DONE],DENY:[DENIED],FSCK:[CLEAN],EXIT:[STOP]},[CURRENT,'Version 1.0.8',DENIED,CLEAN,STOP],[FETCH,SELECTED])
    cold['run']['ready_marker']='[INIT] installed-system-v1: managed terminal spawned pid='
    offline(work,disk,'cold',cold,accel);expect_disk(work,'whole',bundle,False)
    assert CTRL+'/commit-000001' in data_paths(disk) and CTRL+'/commit-000002' not in data_paths(disk)
    print('[PBC-INSTALLED] verified fetched first generation, actual native help, duplicate refusal and cold offline reopen')

if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__)
    for arg in ('stock','stage','review'):p.add_argument('--'+arg,type=Path,required=True)
    p.add_argument('--workdir',type=Path,default=ROOT/'build/pbc-installed-package');p.add_argument('--accel',choices=('tcg','kvm'),default='tcg');a=p.parse_args();a.workdir.mkdir(parents=True,exist_ok=True);test(Path(tempfile.mkdtemp(prefix='pbc-installed-',dir=a.workdir.resolve())),a.stock,a.stage,a.review,a.accel)
