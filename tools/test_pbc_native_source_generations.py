#!/usr/bin/env python3
"""Installed source bzip2 and independently native-built zlib graph, on private images only."""
import argparse
import json
from pathlib import Path
import subprocess
import sys
import tempfile

import test_pbc_installed_source as src
from test_pbc_installed_package import DENY, DENIED, FSCK, CLEAN, EXIT, STOP, DONE
from test_pbc_real_generations import (check_receipt, current, selected,
    cmd_run, data_range, read_pbc_hashes, NO_EXE, STALE, FAILED)
from fixtures.pbc_generation_two.make_graph import canonical, sha, verified_package
from install_disk import format_dunitfs
from pbc_network_fixture import generate_source, SOURCE_SIZE
from test_protected_installer import manifest

ZLIB_PIN = 'a7cd265be4021cd8eaed90f96cc57889b10fd71fff5624efe8fdf86e1c675026'
GRAPH_PIN = 'e75551276e1b482c3bbf84a01a6364c0e904ba13a71cad7ad9e83ed548173372'
HEAD2 = 'e55a2670e8e2c61873ad72c0b89814371ca46d9e8b1a0c989a02161d6bd79155'
HEAD3 = '321f4a9546de82be7a37c8f751b0e5a40cf7298358a5363b71a9a3e8748869f0'

def graph(bzip, bzip_review, zlib, zlib_review):
    bp, bf = verified_package(bzip, bzip_review, src.PIN, 'bzip2')
    zp, zf = verified_package(zlib, zlib_review, ZLIB_PIN, 'zlib')
    abi = 'cc71f26bb443a90817cb52179c141ed136e5bbd4bcfddc232d8bf54894c1bf01'
    for review in (bzip_review, zlib_review):
        doc = json.loads(review.read_bytes())
        assert (doc['sdk_sha256'], doc['abi_sha256']) == (src.SDK, abi)
    plan = canonical({'format':1, 'kind':'combined-fixture-graph-review',
                      'original_reviews':{'bzip2':src.PIN,'zlib':ZLIB_PIN},
                      'sdk_sha256':src.SDK,'abi_sha256':abi})
    assert sha(plan) == '6f6a1182df57d7e9391205bbab1519b39b610ed18526f23cc2a21a60b1828416'
    review = canonical({'format':1,'kind':'offline-stage-review','target':'x86_64',
                        'plan_sha256':sha(plan),'sdk_sha256':src.SDK,'abi_sha256':abi,
                        'packages':[bp,zp]})
    assert sha(review) == GRAPH_PIN and len(review) == 1653
    first = {'packages/bzip2/'+p:b for p,b in bf.items()}
    second = first | {'packages/zlib/'+p:b for p,b in zf.items()}
    assert len(second) == 9 and sum(map(len,second.values())) == 558284
    return first | {'review.json':bzip_review.read_bytes()}, second | {'review.json':review}, plan

def boot(work,disk,name,commands,waits,required,forbidden,accel,fixture=None):
    lane=work/name;lane.mkdir()
    m=manifest(commands,waits,required,forbidden)
    m['run']['ready_marker']=src.READY
    # Native compilation may take several minutes under TCG.
    for action in m['run']['command_actions'].get(src.INSTALL,[]):
        action['timeout']=660
    if fixture:
        m['run']['net_pbc_https']={'fixture':str(fixture),'mode':'source'}
    markers=lane/'markers.json';markers.write_text(json.dumps(m,indent=2)+'\n')
    args=[sys.executable,str(src.ROOT/'tools/qemu_test.py'),'--disk',str(disk),
          '--disk-bus','nvme','--uefi','--accel',accel,'--cpus','2','--mem','2G',
          '--qmp-transport','stdio','--timeout','1200','--boot-timeout','180',
          '--cmd-timeout','1000','--markers-file',str(markers),'--workdir',str(lane),'--json']
    if not fixture:args+=['--qemu-arg=-nic','--qemu-arg=none']
    with (lane/'result.json').open('w') as out,(lane/'stderr.log').open('w') as err:
        subprocess.run(args,cwd=src.ROOT,stdout=out,stderr=err,check=True)
    assert json.loads((lane/'result.json').read_text())['ok']
    serial=(lane/'qemu-serial.full.log').read_text(errors='replace')
    if fixture:
        assert serial.count(src.REQUEST)==1
        assert serial.index(src.FETCH)<serial.index(src.EXTRACT)<serial.index(src.BUILT)<serial.index(src.SELECTED)
        peer=json.loads((lane/'net-peer.json').read_text())
        assert peer['ok'] and peer['http_response_bytes']>SOURCE_SIZE
    print('[PBC-SOURCE-GRAPHS] verified actual',name,flush=True)

def test(work,a):
    first,second,plan=graph(a.bzip,a.bzip_review,a.zlib,a.zlib_review)
    (work/'combined-review-context.json').write_bytes(plan)
    (work/'graph-review.json').write_bytes(second['review.json'])
    fixture=work/'fixture';generate_source(a.archive,fixture)
    disk,fences,raw=src.build_disk(work/'seed',a.stock,a.capsule,a.review,a.restore,a.builder,a.compact_builder,fixture)
    assert raw==first['review.json']
    start,count=data_range(disk)
    # Seed only ordinary inbox on the disposable, never-booted disk.
    inbox={'/var/pbc-inbox/graph2/'+p:b for p,b in second.items()}
    format_dunitfs(disk,start,count,inbox,version=3,
                    directories=('/users','/var','/var/pbc','/var/pbc-inbox'))
    assert read_pbc_hashes(disk)[0]=={} and src.disk_fences(disk)==fences
    stage='pbc stage graph2 pbc-stage-graph2 '+GRAPH_PIN
    select='pbc select pbc-stage-graph2 '+GRAPH_PIN+' '+src.HEAD
    cur2='pbc current '+HEAD2
    b2=cmd_run('bzip2',HEAD2,True);z2=cmd_run('zlib',HEAD2);stale=cmd_run('bzip2',src.HEAD,True)
    c2=current('pbc-stage-graph2',HEAD2);s2=selected('pbc-stage-graph2',HEAD2)
    base={src.WRITE:[src.WRITE_DENY],DENY:[DENIED],FSCK:[CLEAN],EXIT:[STOP]}
    fences_required=['[DUNIT-ROOT] session-v1 system=read-only data=/persist tmp=volatile',
                     '[NVME] registered nvme0n1',src.WRITE_DENY,DENIED,CLEAN,STOP]
    waits=base|{src.BIN:[src.BINARY_REFUSE],
        src.INSTALL:[src.CHECKED,src.REQUEST,src.FETCH,src.EXTRACT,src.BUILT,src.SELECTED,DONE],
        src.RUN:[src.CURRENT,'Version 1.0.8',DONE],
        stage:['[PBC-MANAGED] protected candidate synced/read back: 9 files',DONE],
        select:[s2,DONE],cur2:[c2,DONE],b2:[c2,'Version 1.0.8',DONE],
        z2:[NO_EXE,FAILED],stale:[STALE,FAILED]}
    boot(work,disk,'selected',[src.BIN,src.INSTALL,src.RUN,stage,select,cur2,b2,z2,stale,src.WRITE,DENY,FSCK,EXIT],
         waits,fences_required+[src.FETCH,src.BUILT,src.SELECTED,s2,c2,NO_EXE,STALE],
         ['[PBC-INSTALLED-SOURCE] refused','[PBC-NATIVE-BUILD] FAIL'],a.accel,fixture)
    assert src.disk_fences(disk)==fences
    check_receipt(work,disk,'selected',first,second,[src.HEAD,HEAD2])
    rollback='pbc rollback pbc-stage-bzip2 '+src.PIN+' '+HEAD2
    b3=cmd_run('bzip2',HEAD3,True);z3=cmd_run('zlib',HEAD3)
    c3=current('pbc-stage-bzip2',HEAD3);s3=selected('pbc-stage-bzip2',HEAD3)
    waits=base|{cur2:[c2,DONE],b2:[c2,'Version 1.0.8',DONE],
                rollback:[s3,DONE],b3:[c3,'Version 1.0.8',DONE],z3:[NO_EXE,FAILED],
                stale:[STALE,FAILED]}
    boot(work,disk,'rollback',[cur2,b2,rollback,b3,z3,stale,src.WRITE,DENY,FSCK,EXIT],
         waits,fences_required+[c2,s3,c3,NO_EXE,STALE],[src.FETCH,src.REQUEST],a.accel)
    assert src.disk_fences(disk)==fences
    after=check_receipt(work,disk,'rollback',first,second,[src.HEAD,HEAD2,HEAD3])
    boot(work,disk,'cold',[b3,z3,src.WRITE,DENY,FSCK,EXIT],waits,
         fences_required+[c3,NO_EXE],[src.FETCH,src.REQUEST,s3],a.accel)
    assert src.disk_fences(disk)==fences
    assert check_receipt(work,disk,'cold',first,second,[src.HEAD,HEAD2,HEAD3])==after
    print('[PBC-SOURCE-GRAPHS] both exact native package inventories retained, three commits, rollback cold identical',flush=True)

if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__)
    for arg in ('stock','capsule','review','restore','builder','compact-builder','archive','bzip','bzip-review','zlib','zlib-review','workdir'):
        p.add_argument('--'+arg,type=Path,required=True)
    p.add_argument('--accel',choices=('tcg','kvm'),default='tcg')
    a=p.parse_args();a.workdir.mkdir(parents=True,exist_ok=True)
    test(Path(tempfile.mkdtemp(prefix='native-source-graphs-',dir=a.workdir.resolve())),a)
