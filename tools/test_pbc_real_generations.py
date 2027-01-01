#!/usr/bin/env python3
"""Actual installed two-package graph selection, native execution and rollback."""
import argparse
import hashlib
import json
from pathlib import Path
import struct
import tempfile
import zlib
from pbc_network_fixture import generate
from pack_protected_installer import build as build_protected,make_live_iso,MIB
from install_disk import format_dunitfs
from test_protected_installer import expect_disk,manifest,run_case,VERIFIED,COMMITTED,SUCCESS,PREVIEW
from test_pbc_installed_package import ROOT,HEAD,CTRL,INSTALL,RUN,DENY,FSCK,EXIT,DONE,CURRENT,SELECTED,CLEAN,DENIED,STOP,FETCH,offline
from fixtures.preserve_install.check_fixture import load_gpt,read,digest
from fixtures.pbc_generation_two.make_graph import BZIP_PIN,sha

GRAPH_PIN='ecd8e49d0f508393d00030cd22bc47f50138bffaee2e9de0aafe7e4893977e52'
HEAD2='a10818d03d2a5cfeb0b554892b35a523e9b21223d9ffb54d63778b202d73551a'
HEAD3='81432daf38cb935e07c6224cd18f06bcdc196c417ed4d7675c2d82e93065799d'
READY='[INIT] installed-system-v1: managed terminal spawned pid='
# printf emits version and suffix in separate native stdout records.
PROOF='[PBC-ZLIB-PROOF] version=1.4'
PROOF_SUFFIX=' native compressed roundtrip PASS'
STALE='[PBC-MANAGED] refused: trusted generation head mismatch'
NO_EXE='[PBC-MANAGED] refused: selected generation has no declared package executable'
FAILED='pbc: ordinary PBC operation refused'

def data_range(disk):
    with disk.open('rb') as f:
        _,rows=load_gpt(f,'primary',disk.stat().st_size//512)
        start,end=struct.unpack_from('<QQ',rows[256:384],32)
        return start,end-start+1

def read_pbc_hashes(disk):
    start,count=data_range(disk)
    with disk.open('rb') as f:
        h=read(f,start,1);assert h==read(f,start+1,1) and h[:8]==b'DUNITFS3'
        active,rows,record,bitmap,slot=struct.unpack_from('<IIIII',h,32)
        assert active in (0,1) and rows==1024 and record==256
        a,b,first_data=struct.unpack_from('<QQQ',h,64)
        raw=read(f,start+(a if active==0 else b),slot)
        assert zlib.crc32(raw)==struct.unpack_from('<I',h,88)[0]
        table=raw[bitmap*512:]
        out={}
        for at in range(0,len(table),record):
            node=table[at:at+record]
            if not node[0] or node[1]!=1:continue
            n,=struct.unpack_from('<H',node,128);assert 0<n<=120
            name=node[132:132+n].decode()
            if not name.startswith('var/pbc/'):continue
            assert name not in out and zlib.crc32(node[:252])==struct.unpack_from('<I',node,252)[0]
            size,=struct.unpack_from('<Q',node,8);assert 0<=size<=4*1024*1024
            remaining=size;payload=bytearray();assert node[4]<=6
            for i in range(node[4]):
                extent,blocks=struct.unpack_from('<QQ',node,32+16*i)
                assert first_data<=extent and 0<blocks and extent+blocks<=count
                take=min(remaining,blocks*512);f.seek((start+extent)*512);payload.extend(f.read(take));remaining-=take
            assert remaining==0 and len(payload)==size
            out[name]=sha(payload)
        return out,digest(f,start,count),struct.unpack_from('<Q',h,24)[0]

def graph_files(path,review,pin):
    raw=review.read_bytes();assert sha(raw)==pin
    packages=json.loads(raw)['packages'];out={}
    for package in packages:
        for row in package['files']:
            rel=package['name']+'/'+row['path'];data=(path/rel).read_bytes()
            assert len(data)==row['size'] and sha(data)==row['sha256'];out['packages/'+rel]=data
    out['review.json']=raw
    return out

def selected(leaf,head):return '[PBC-GEN] selected '+leaf+' head='+head
def current(leaf,head):return '[PBC-GEN] current '+leaf+' head='+head
def cmd_run(package,head,help=False):return 'pbc run '+package+(' -h' if help else '')+' --head '+head

def check_receipt(work,disk,phase,first,second,heads):
    found,data,generation=read_pbc_hashes(disk)
    expected={f'{CTRL}/commit-{i:06d}':head for i,head in enumerate(heads,1)}
    for leaf,files in [('pbc-stage-bzip2',first),('pbc-stage-graph2',second)]:
        expected.update({f'var/pbc/{leaf}/{name}':sha(body) for name,body in files.items()})
    assert found==expected
    receipt={'generation':generation,'data_sha256':data,'files':found}
    (work/(phase+'-receipt.json')).write_text(json.dumps(receipt,sort_keys=True,indent=2)+'\n')
    return receipt

def test(work,stock,bzip,review,graph,accel):
    first=graph_files(bzip,review,BZIP_PIN);second=graph_files(graph/'packages',graph/'review.json',GRAPH_PIN)
    assert all(second[k]==v for k,v in first.items() if k!='review.json')
    fixture=work/'fixture';generate(bzip,review,fixture)
    bundle=work/'protected';build_protected(ROOT,stock,bundle,network_v1=True,fetch_fixture=fixture,fetch_on_request=True)
    iso=make_live_iso(ROOT,bundle)
    disk=work/'whole.img'
    with disk.open('xb') as f:f.truncate(512*MIB)
    plan,apply='install.dunit nvme0n1 --plan-whole','install.dunit nvme0n1 --apply-whole --yes'
    run_case(work,iso,'whole','apply',manifest([plan,apply],{plan:[PREVIEW],apply:[VERIFIED,COMMITTED,SUCCESS]},[PREVIEW,VERIFIED,COMMITTED,SUCCESS],['Persistent filesystem mounted at /persist']),accel)
    expect_disk(work,'whole',bundle,True)
    # Seed *only ordinary* inbox on this fresh, never-booted regular disk;
    # all protected candidates and journal records must be created natively.
    start,count=data_range(disk)
    with disk.open('rb') as f:assert read(f,start,1)[8:12]==b'\x03\0\0\0'
    entries={'/var/pbc-inbox/graph2/'+name:data for name,data in second.items()}
    format_dunitfs(disk,start,count,entries,version=3,directories=('/users','/var','/var/pbc','/var/pbc-inbox'))
    assert read_pbc_hashes(disk)[0]=={}

    stage='pbc stage graph2 pbc-stage-graph2 '+GRAPH_PIN
    select='pbc select pbc-stage-graph2 '+GRAPH_PIN+' '+HEAD
    z2=cmd_run('zlib-proof',HEAD2);b2=cmd_run('bzip2',HEAD2,True)
    zlib2=cmd_run('zlib',HEAD2);stale=cmd_run('bzip2',HEAD,True)
    c2=current('pbc-stage-graph2',HEAD2);s2=selected('pbc-stage-graph2',HEAD2)
    waits={INSTALL:[FETCH,SELECTED,DONE],RUN:[CURRENT,'Version 1.0.8',DONE],
           stage:['[PBC-MANAGED] protected candidate synced/read back: 10 files',DONE],select:[s2,DONE],
           z2:[c2,'[PBC-GEN] launching declared executable zlib-proof',PROOF,PROOF_SUFFIX,DONE],
           b2:[c2,'Version 1.0.8',DONE],zlib2:[NO_EXE,FAILED],stale:[STALE,FAILED],
           DENY:[DENIED],FSCK:[CLEAN]}
    commands=[INSTALL,RUN,stage,select,z2,b2,zlib2,stale,DENY,FSCK]
    data=manifest(commands,waits,[FETCH,SELECTED,s2,c2,PROOF,PROOF_SUFFIX,NO_EXE,STALE,DENIED,CLEAN],['[PBC-FETCH] refused'])
    data['run'].update(net_pbc_https={'fixture':str(fixture),'mode':'good'},ready_marker=READY,actions=[{'type_text':EXIT},{'wait_marker':STOP,'timeout':30}])
    run_case(work,iso,'whole','second-selected',data,accel,installed=True)
    assert json.loads((work/'second-selected-run/net-peer.json').read_text())['ok']
    expect_disk(work,'whole',bundle,False)
    check_receipt(work,disk,'second-selected',first,second,[HEAD,HEAD2])

    rollback='pbc rollback pbc-stage-bzip2 '+BZIP_PIN+' '+HEAD2
    b3=cmd_run('bzip2',HEAD3,True);z3=cmd_run('zlib-proof',HEAD3)
    c3=current('pbc-stage-bzip2',HEAD3);s3=selected('pbc-stage-bzip2',HEAD3)
    waits={z2:[c2,PROOF,PROOF_SUFFIX,DONE],rollback:[s3,DONE],b3:[c3,'Version 1.0.8',DONE],
           z3:[NO_EXE,FAILED],DENY:[DENIED],FSCK:[CLEAN],EXIT:[STOP]}
    cold=manifest([z2,rollback,b3,z3,DENY,FSCK,EXIT],waits,[c2,PROOF,PROOF_SUFFIX,s3,c3,NO_EXE,DENIED,CLEAN,STOP],[FETCH])
    cold['run']['ready_marker']=READY
    offline(work,disk,'rollback',cold,accel);expect_disk(work,'whole',bundle,False)
    after=check_receipt(work,disk,'rollback',first,second,[HEAD,HEAD2,HEAD3])

    waits={b3:[c3,'Version 1.0.8',DONE],z3:[NO_EXE,FAILED],DENY:[DENIED],FSCK:[CLEAN],EXIT:[STOP]}
    data=manifest([b3,z3,DENY,FSCK,EXIT],waits,[c3,NO_EXE,DENIED,CLEAN,STOP],[FETCH,PROOF,PROOF_SUFFIX,s3])
    data['run']['ready_marker']=READY
    offline(work,disk,'rollback-cold',data,accel);expect_disk(work,'whole',bundle,False)
    assert check_receipt(work,disk,'rollback-cold',first,second,[HEAD,HEAD2,HEAD3])==after
    print('[PBC-REAL-GENERATIONS] two real selected graphs, native zlib and bzip2, retained bytes, rollback and cold reopen verified')

if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__)
    for arg in ('stock','bzip','review','graph'):p.add_argument('--'+arg,type=Path,required=True)
    p.add_argument('--workdir',type=Path,default=ROOT/'build/pbc-real-generations')
    p.add_argument('--accel',choices=('tcg','kvm'),default='tcg')
    a=p.parse_args();a.workdir.mkdir(parents=True,exist_ok=True)
    test(Path(tempfile.mkdtemp(prefix='pbc-graphs-',dir=a.workdir.resolve())),a.stock,a.bzip,a.review,a.graph,a.accel)
