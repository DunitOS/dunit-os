#!/usr/bin/env python3
"""Actual installed closed zlib source recipe on a disposable regular NVMe image."""
import argparse
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

import test_pbc_installed_source as base
from test_pbc_installed_package import CTRL,DENY,DENIED,FSCK,CLEAN,EXIT,STOP,DONE,data_paths
from test_pbc_real_generations import read_pbc_hashes, NO_EXE, FAILED
from pbc_network_fixture import generate_zlib_source,ZLIB_SOURCE_POLICY,ZLIB_SOURCE_SIZE
from pack_pbc_source_live import check

FIX=base.ROOT/'tools/fixtures/pbc_source_zlib'
sys.path.insert(0,str(FIX))
from compact_sdk_inputs import sdk_entries, SDK_PIN

PIN='a7cd265be4021cd8eaed90f96cc57889b10fd71fff5624efe8fdf86e1c675026'
HEAD='de38c7da5f94e8730a6ac0d07583ea32cbeff9b8cbc5db3736146fb63d1bbdbc'
MARKER=b'DUNIT-PBC-INSTALLED-ZLIB-SOURCE-C-V1\n'
CHECKED='[PBC-INSTALLED-ZLIB] immutable compact C context, 560 SDK entries and native tools verified'
FETCH='[PBC-FETCH] HTTPS verified 1569180 bytes, fresh /tmp/pbc-net-inbox/zlib-source.tar.gz'
EXTRACT='[PBC-ZLIB] pinned gzip and 311 tar records verified, exact 29 sources extracted'
EXAMPLE='[PBC-ZLIB-SOURCE] unmodified upstream example native exit=0'
BUILT='[PBC-INSTALLED-ZLIB] native source candidate verified: 5 files, 284026 bytes; no protected write'
SELECTED='[PBC-GEN] selected pbc-stage-zlib head='+HEAD
CURRENT='[PBC-GEN] current pbc-stage-zlib head='+HEAD
INSTALL='pbc -i zlib';DUP='pbc  -i zlib'
WRONG='pbc -i bzip2';BIN='pbc -i bzip2 --binary';ZBIN='pbc -i zlib --binary'
WRONG_REFUSE='installed source compiler context not provisioned; no binary fallback'
ZBIN_REFUSE='pbc: use -i bzip2 [--binary] | -i zlib'
CURRENT_CMD='pbc current '+HEAD;RUN='pbc run zlib --head '+HEAD
def context(restore,sdk_inventory,builder):
    files={};execs=set();ctx=base.CONTEXT
    for path,data in sdk_entries(restore,sdk_inventory).items():
        if path.startswith(('/clang-res/','/clang-sdk/')):dest=ctx+path
        elif path.startswith('/app/'):
            dest='/system/libexec/pbc-tools/'+path.removeprefix('/app/');execs.add(dest)
        else:raise ValueError('unexpected compact SDK input')
        files[dest]=data
    tool='/system/libexec/pbc-tools/zlib-build-guest'
    files.update({ctx+'/installed-zlib-source-profile.v1':MARKER,
        ctx+'/sdk-inventory.json':check(sdk_inventory,SDK_PIN,128*1024),
        ctx+'/zlib-source-review.json':check(FIX/'source-review.json','9910e77f3e7788eb2fe4beb90262b3f039762217e1cf47d6eb8db69e421dc4aa',128*1024),
        ctx+'/zlib-review.json':check(FIX/'review.json',PIN,128*1024),
        tool:check(builder,'95f538060f3b048479af4146bc645cbfbcaa50c4f54fdaca3120610289c99c2f',60728,True)})
    execs.add(tool)
    if any(p.endswith(('/libz.a','/zlib-source.tar.gz')) for p in files):
        raise ValueError('unexpected prebuilt/source payload')
    return files,frozenset(execs)

def run(work,disk,mode,fixture,accel):
    lane=work/mode;lane.mkdir()
    waits={WRONG:[WRONG_REFUSE],BIN:[base.BINARY_REFUSE],ZBIN:[ZBIN_REFUSE],
           base.WRITE:[base.WRITE_DENY],DENY:[DENIED],FSCK:[CLEAN],EXIT:[STOP]}
    fences=['[DUNIT-ROOT] session-v1 system=read-only data=/persist tmp=volatile',
            '[NVME] registered nvme0n1',DENIED,base.WRITE_DENY,CLEAN,STOP]
    forbidden=['[PANIC]','[USER-FAULT]']
    negatives=[WRONG,BIN,ZBIN]
    if mode=='good':
        commands=negatives+[INSTALL,CURRENT_CMD,RUN,DUP,base.WRITE,DENY,FSCK,EXIT]
        waits|={INSTALL:[CHECKED,base.REQUEST,FETCH,EXTRACT,EXAMPLE,BUILT,SELECTED,DONE],
                CURRENT_CMD:[CURRENT,DONE], RUN:[NO_EXE,FAILED],DUP:['trusted generation head mismatch']}
        required=fences+[WRONG_REFUSE,base.BINARY_REFUSE,ZBIN_REFUSE,CHECKED,base.REQUEST,FETCH,EXTRACT,EXAMPLE,BUILT,SELECTED,CURRENT,NO_EXE,'trusted generation head mismatch']
        forbidden+=['[PBC-INSTALLED-ZLIB] refused','[PBC-ZLIB-SOURCE] FAIL']
    elif mode=='cold':
        commands=[CURRENT_CMD,RUN,base.WRITE,DENY,FSCK,EXIT]
        waits|={CURRENT_CMD:[CURRENT,DONE],RUN:[NO_EXE,FAILED]}
        required=fences+[CURRENT,NO_EXE];forbidden+=[base.REQUEST,FETCH,EXTRACT,BUILT,SELECTED]
    elif mode=='context-corrupt':
        refusal='[PBC-INSTALLED-ZLIB] refused: payload digest mismatch'
        commands=negatives+[INSTALL,base.WRITE,DENY,FSCK,EXIT]
        waits|={INSTALL:[refusal,FAILED]}
        required=fences+[WRONG_REFUSE,base.BINARY_REFUSE,ZBIN_REFUSE,refusal]
        forbidden+=[CHECKED,base.REQUEST,FETCH,EXTRACT,BUILT,SELECTED,'[PBC-GEN] new empty control']
    else:
        commands=negatives+[INSTALL,DUP,base.WRITE,DENY,FSCK,EXIT]
        repeat='one-shot package fetch already attempted'
        waits|={INSTALL:[CHECKED,base.REQUEST,base.BAD_FETCH],DUP:[repeat]}
        required=fences+[WRONG_REFUSE,base.BINARY_REFUSE,ZBIN_REFUSE,CHECKED,base.REQUEST,base.BAD_FETCH,repeat]
        forbidden+=[FETCH,EXTRACT,BUILT,SELECTED,'[PBC-GEN] new empty control','[PBC-ZLIB-SOURCE]']
        if mode=='corrupt':required+=['[PBC-FETCH] response identity, size or digest refused']
    data={'run':{'ready_marker':base.READY,'cmd':commands,'command_actions':{
            c:[{'wait_marker':m,'timeout':660 if c==INSTALL else 60} for m in waits[c]] for c in commands}},
          'required':['[TERM-007] Starting main loop']+required,'forbidden':forbidden}
    if mode in ('good','corrupt'):
        data['run']['net_pbc_https']={'fixture':str(fixture),'mode':'zlib-source' if mode=='good' else 'zlib-source-corrupt'}
    markers=lane/'markers.json';markers.write_text(json.dumps(data,indent=2)+'\n')
    args=[sys.executable,str(base.ROOT/'tools/qemu_test.py'),'--disk',str(disk),'--disk-bus','nvme','--uefi','--accel',accel,
          '--cpus','2','--mem','2G','--qmp-transport','stdio','--timeout','1200','--boot-timeout','180','--cmd-timeout','1000',
          '--markers-file',str(markers),'--workdir',str(lane),'--json']
    if mode not in ('good','corrupt'):args+=['--qemu-arg=-nic','--qemu-arg=none']
    with (lane/'result.json').open('w') as result,(lane/'stderr.log').open('w') as err:
        subprocess.run(args,cwd=base.ROOT,stdout=result,stderr=err,check=True)
    assert json.loads((lane/'result.json').read_text())['ok']
    serial=(lane/'qemu-serial.full.log').read_text(errors='replace')
    if mode not in ('cold','context-corrupt'):
        assert serial.count(base.REQUEST)==1
        assert serial.index(WRONG_REFUSE)<serial.index(base.BINARY_REFUSE)<serial.index(ZBIN_REFUSE)<serial.index(CHECKED)<serial.index(base.REQUEST)
    if mode=='good':assert serial.index(FETCH)<serial.index(EXTRACT)<serial.index(EXAMPLE)<serial.index(BUILT)<serial.index(SELECTED)
    if mode in ('good','corrupt'):
        peer=json.loads((lane/'net-peer.json').read_text());assert peer['ok'] and peer['http_response_bytes']>ZLIB_SOURCE_SIZE
    print('[PBC-INSTALLED-ZLIB] verified actual',mode,flush=True)

def receipt(disk):
    found,data,generation=read_pbc_hashes(disk)
    expected={f'{CTRL}/commit-000001':HEAD,'var/pbc/pbc-stage-zlib/review.json':PIN}
    for package in json.loads((FIX/'review.json').read_bytes())['packages']:
        for f in package['files']:expected['var/pbc/pbc-stage-zlib/packages/'+package['name']+'/'+f['path']]=f['sha256']
    assert found==expected
    return {'files':found,'data_sha256':data,'generation':generation}

if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__)
    for arg in ('restore','sdk-inventory','builder','archive','workdir'):p.add_argument('--'+arg,type=Path,required=True)
    p.add_argument('--accel',choices=('tcg','kvm'),default='tcg')
    p.add_argument('--lanes',nargs='+',choices=('good','corrupt','no-link','context-corrupt'),default=['good','corrupt','no-link','context-corrupt'])
    a=p.parse_args();a.workdir.mkdir(parents=True,exist_ok=True)
    work=Path(tempfile.mkdtemp(prefix='pbc-installed-zlib-',dir=a.workdir.resolve()))
    fixture=work/'fixture';generate_zlib_source(a.archive,fixture)
    files,execs=context(a.restore,a.sdk_inventory,a.builder)
    fresh,fences=base.build_disk_from_context(work/'seed',files,execs,fixture,ZLIB_SOURCE_POLICY)
    for mode in a.lanes:
        disk=work/(mode+'.img');expected_fences=fences
        if mode=='context-corrupt':
            files,execs=context(a.restore,a.sdk_inventory,a.builder)
            tampered,expected_fences=base.build_disk_from_context(work/'tampered-seed',files,execs,fixture,ZLIB_SOURCE_POLICY,tamper_context=True)
            shutil.copyfile(tampered,disk)
        else:shutil.copyfile(fresh,disk)
        run(work,disk,mode,fixture,a.accel);assert base.disk_fences(disk)==expected_fences
        if mode=='good':
            before=receipt(disk);(work/'good'/'receipt.json').write_text(json.dumps(before,indent=2,sort_keys=True)+'\n')
            run(work,disk,'cold',fixture,a.accel);assert base.disk_fences(disk)==fences
            after=receipt(disk);assert after==before
            (work/'cold'/'receipt.json').write_text(json.dumps(after,indent=2,sort_keys=True)+'\n')
        else:
            assert read_pbc_hashes(disk)[0]=={}
            assert not any(path.startswith('var/pbc/') for path in data_paths(disk))
