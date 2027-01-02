#!/usr/bin/env python3
"""Isolated installed compact-C source profile on disposable regular NVMe images.

This test-only image uses existing System V3/Data V3 wire and expanded geometry.
It neither changes the production installer nor supplies real public CA policy.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import tempfile
from pack_pbc_source_live import source_entries,ROOT,check
from pack_protected_installer import read_regular
from installed_system import load_installed_system,_read_program
from install_disk import (_dunitfs_geometry,_dunitfs_payload_blocks,system_nodes,MIB,SECTOR_SIZE,
    format_dunitfs,format_esp,copy_boot_files,_verify_packaged_esp,DUNIT_SYSTEM_TYPE_GUID,
    DUNIT_DATA_TYPE_GUID,ESP_START_MIB,ESP_END_MIB,EXPANDED_SYSTEM_END_MIB,EXPANDED_IMAGE_MIB)
from fixtures.preserve_install import make_fixture as gpt
from fixtures.preserve_install.check_fixture import load_gpt,digest
from pbc_network_fixture import generate_source,SOURCE_POLICY,SOURCE_SIZE
from test_pbc_real_generations import read_pbc_hashes
from test_pbc_installed_package import CTRL,DENY,DENIED,FSCK,CLEAN,STOP,EXIT,DONE,data_paths
from pbc_protected_discovery import DISCOVERY_COMMANDS,DISCOVERY_WAITS,DISCOVERY_MARKERS,verify_discovery

SDK='10cd7e3b53c34959f69727e8323ef6db16a2eb1a11c2389dbf637fe0733e5f4b'
SOURCE='864a38714bcbc3bd96c2bb4e19aeb8682fad0da1a8b1e7abd52149a6f7b5420c'
PIN='ad6917f071c383dd4e3e21308eb530634707f7c8028f7ae29429e8ebdba3db30'
HEAD='572202cd7f80b0431efdd7314847d86e7e9e4dbcd6c08b4a9155583f163ccb6d'
BUILDER='4def21cbb9cd6fc6a5619d160e3495e9293159a1fb8bbc5d9483029eb0fc9612'
CONTEXT='/system/libexec/pbc-context'
MARKER=b'DUNIT-PBC-INSTALLED-SOURCE-C-V1\n'
FETCHER_POLICY=b'name = "pbc-fetcher"\nexec = "/system/libexec/pbc_fetcher"\nnet_connect = 2\nrestart = "never"\ncritical = false\nmax_restarts = 0\n'
READY='[INIT] installed-system-v1: managed terminal spawned pid='
CHECKED='[PBC-INSTALLED-SOURCE] immutable compact C context, 560 SDK entries and native tools verified'
FETCH='[PBC-FETCH] HTTPS verified 810029 bytes'
REQUEST='[INIT] pbc-fetcher: operator requested package'
EXTRACT='[PBC-SOURCE] independently pinned network source tar, exact 56 records and 11 reviewed members extracted'
BUILT='[PBC-INSTALLED-SOURCE] native source candidate verified: 4 files, 274258 bytes; no protected write'
SELECTED='[PBC-GEN] selected pbc-stage-bzip2 head='+HEAD
CURRENT='[PBC-GEN] current pbc-stage-bzip2 head='+HEAD
BINARY_REFUSE='source-only installed profile has no binary fallback'
BAD_FETCH='requested HTTPS package fetch failed'
BIN='pbc -i bzip2 --binary';INSTALL='pbc -i bzip2';DUP='pbc  -i bzip2';RUN='pbc run bzip2 -h'
WRITE='touch /system/libexec/pbc-context/denied';WRITE_DENY='touch: /system/libexec/pbc-context/denied: EACCES'

def sha(data):return hashlib.sha256(data).hexdigest()
def canonical(x):return (json.dumps(x,sort_keys=True,separators=(',',':'))+'\n').encode()
def compact_review(raw,pin):
    obj=json.loads(raw);obj['sdk_sha256']=SDK;body=canonical(obj)
    if sha(body)!=pin:raise RuntimeError('compact review identity differs')
    return body

def compact_context(stock,capsule,review,restore,builder,compact_builder):
    _,extras=source_entries(stock,capsule,review,restore,builder,network=True)
    full=json.loads(extras['/assets/pbc-live/sdk-inventory.json'])
    libs={'/clang-sdk/lib/'+p for p in ['crt1.o','crti.o','crtn.o','libc.a','libclang_rt.builtins-x86_64.a']}
    rows=[row for row in full if row['path'].startswith('/clang-res/include/') or
          row['path'].startswith('/clang-sdk/include/') and not row['path'].startswith('/clang-sdk/include/c++/') or row['path'] in libs]
    raw=canonical(rows)
    if len(rows)!=560 or sha(raw)!=SDK:raise RuntimeError('compact C SDK inventory differs')
    files={CONTEXT+row['path']:extras[row['path']] for row in rows}
    tools={f'/system/libexec/pbc-tools/{name}':extras[f'/app/{name}'] for name in ['clang','ld.lld','llvm-ar']}
    tools['/system/libexec/pbc-tools/bzip2-build-guest']=check(compact_builder,BUILDER,61504,True)
    files.update(tools)
    files.update({CONTEXT+'/installed-source-profile.v1':MARKER,CONTEXT+'/sdk-inventory.json':raw,
                  CONTEXT+'/source-review.json':compact_review(extras['/assets/pbc-live/source-review.json'],SOURCE),
                  CONTEXT+'/review.json':compact_review(extras['/assets/pbc-live/review.json'],PIN),
                  CONTEXT+'/native_witness.c':extras['/assets/pbc-live/native_witness.c']})
    return files,frozenset(tools)

def disk_fences(disk):
    blocks=disk.stat().st_size//SECTOR_SIZE
    with disk.open('rb') as f:
        ap=load_gpt(f,'primary',blocks)[1];ab=load_gpt(f,'backup',blocks)[1]
        if ap!=ab:raise RuntimeError('GPT disagreement')
        spans=[struct.unpack_from('<QQ',ap,i*128+32) for i in range(3)]
        return {'gpt_sha256':sha(ap),'esp_sha256':digest(f,spans[0][0],spans[0][1]-spans[0][0]+1),
                'system_sha256':digest(f,spans[1][0],spans[1][1]-spans[1][0]+1)}

def build_disk(work,stock,capsule,review,restore,builder,compact_builder,fixture,tamper_context=False):
    compact,execs=compact_context(stock,capsule,review,restore,builder,compact_builder)
    disk,fences=build_disk_from_context(work,compact,execs,fixture,SOURCE_POLICY,tamper_context)
    return disk,fences,compact[CONTEXT+'/review.json']

def build_disk_from_context(work,compact,execs,fixture,expected_policy,tamper_context=False):
    work.mkdir(parents=True,exist_ok=False);disk=work/'fresh.img'
    if disk.resolve().is_relative_to('/dev'):raise RuntimeError('regular image only')
    if tamper_context:
        name=CONTEXT+'/clang-sdk/include/stdio.h'
        body=compact[name]
        if not body:raise RuntimeError('missing tamper witness')
        compact[name]=bytes([body[0]^1])+body[1:]
    session=load_installed_system(ROOT,160*MIB,pbc_v1=True,network_v1=True)
    service=(ROOT/'images/minimal/installed-network-v1/pbc-fetcher.toml').read_bytes()
    if service!=FETCHER_POLICY:raise RuntimeError('fetcher policy changed')
    policy=read_regular(fixture/'pbc-fetch.v1',1024);roots=read_regular(fixture/'roots.dcrt',16*1024)
    if policy!=expected_policy or not roots.startswith(b'DCRT'):raise RuntimeError('invalid private source fixture')
    network={'/system/libexec/pbc_fetcher':_read_program(ROOT,'build/userspace/pbc_fetcher',4*MIB),
        '/system/boot-services/pbc-fetcher.toml':service,'/system/boot-services/pbc-fetch.v1':policy,
        '/system/boot-services/pbc-roots.dcrt':roots,
        '/system/boot-services/pbc-fetch-on-request.v1':b'DUNIT-PBC-FETCH-ON-REQUEST-V1\n'}
    assert not (session.system_files.keys()&compact.keys() or session.system_files.keys()&network.keys() or compact.keys()&network.keys())
    files=session.system_files|compact|network
    executables=session.executables|execs|frozenset(('/system/libexec/pbc_fetcher',))
    geom=_dunitfs_geometry(160*MIB//512,3)
    nodes=system_nodes(files,session.system_directories);payload=_dunitfs_payload_blocks(geom,nodes)
    blocks=EXPANDED_IMAGE_MIB*MIB//SECTOR_SIZE
    spans=[(ESP_START_MIB*MIB//512,ESP_END_MIB*MIB//512),(ESP_END_MIB*MIB//512,EXPANDED_SYSTEM_END_MIB*MIB//512),(EXPANDED_SYSTEM_END_MIB*MIB//512,blocks-33)]
    types=[gpt.guid('C12A7328-F81F-11D2-BA4B-00A0C93EC93B'),DUNIT_SYSTEM_TYPE_GUID,DUNIT_DATA_TYPE_GUID]
    array=bytearray(128*128)
    for i,(span,typ,name) in enumerate(zip(spans,types,['DUNIT-ESP','DUNIT-SYSTEM','DUNIT-DATA'])):
        row=bytearray(128);row[:16]=typ;row[16:32]=gpt.fixed_guid(i+1);struct.pack_into('<QQQ',row,32,span[0],span[1]-1,0)
        b=name.encode('utf-16le');row[56:56+len(b)]=b;array[i*128:(i+1)*128]=row
    mbr=bytearray(512);mbr[446:462]=bytes([0,0,2,0,0xee,0xff,0xff,0xff])+struct.pack('<II',1,blocks-1);mbr[510:]=b'\x55\xaa'
    old=gpt.BLOCKS;gpt.BLOCKS=blocks
    try:
        with disk.open('xb+') as f:
            f.truncate(blocks*512)
            for lba,data in ((0,mbr),(1,gpt.header('primary',array)),(2,array),(blocks-33,array),(blocks-1,gpt.header('backup',array))):
                f.seek(lba*512);f.write(data)
            f.flush();os.fsync(f.fileno())
    finally:gpt.BLOCKS=old
    rescue=work/'rescue-initrd.img';rescue.write_bytes(session.rescue_archive)
    fat=format_esp(disk,spans[0][0],spans[0][1]-spans[0][0],verify_regular_esp=True)
    copy_boot_files(ROOT,fat,ROOT/'limine_minimal.conf','minimal',True,rescue_archive=rescue)
    format_dunitfs(disk,spans[1][0],spans[1][1]-spans[1][0],files,version=3,directories=session.system_directories,executables=executables)
    format_dunitfs(disk,spans[2][0],spans[2][1]-spans[2][0],version=3,directories=session.data_directories)
    _verify_packaged_esp(disk,spans[0][0],spans[0][1]-spans[0][0],fat,ROOT)
    fences=disk_fences(disk);(work/'before.json').write_text(json.dumps({**fences,'nodes':len(nodes),'payload_blocks':payload,'remaining_bytes':(geom['total_blocks']-geom['data_start']-payload)*512},sort_keys=True,indent=2)+'\n')
    assert read_pbc_hashes(disk)[0]=={}
    return disk,fences

def run(work,disk,mode,fixture,accel):
    lane=work/mode;lane.mkdir()
    base_waits={BIN:[BINARY_REFUSE],WRITE:[WRITE_DENY],DENY:[DENIED],FSCK:[CLEAN],EXIT:[STOP]}
    required=['[DUNIT-ROOT] session-v1 system=read-only data=/persist tmp=volatile','[NVME] registered nvme0n1',DENIED,WRITE_DENY,CLEAN,STOP]
    forbidden=['[PANIC]','[USER-FAULT]']
    if mode=='good':
        commands=[BIN,INSTALL,RUN,DUP,WRITE,DENY,FSCK,EXIT]
        waits=base_waits|{INSTALL:[CHECKED,REQUEST,FETCH,EXTRACT,BUILT,SELECTED,DONE],RUN:[CURRENT,'Version 1.0.8',DONE],DUP:['trusted generation head mismatch']}
        required += [BINARY_REFUSE,CHECKED,REQUEST,FETCH,EXTRACT,BUILT,SELECTED,CURRENT,'Version 1.0.8','trusted generation head mismatch']
        forbidden += ['[PBC-INSTALLED-SOURCE] refused','[PBC-NATIVE-BUILD] FAIL']
    elif mode=='cold':
        commands=[RUN,WRITE,DENY,FSCK,EXIT];waits=base_waits|{RUN:[CURRENT,'Version 1.0.8',DONE]}
        required += [CURRENT,'Version 1.0.8'];forbidden += [REQUEST,FETCH,BUILT,SELECTED]
    elif mode=='context-corrupt':
        refusal='[PBC-INSTALLED-SOURCE] refused: payload digest mismatch'
        commands=[BIN,INSTALL,WRITE,DENY,FSCK,EXIT];waits=base_waits|{INSTALL:[refusal,'pbc: ordinary PBC operation refused']}
        required += [BINARY_REFUSE,refusal];forbidden += [CHECKED,REQUEST,FETCH,EXTRACT,BUILT,SELECTED,'[PBC-GEN] new empty control','[PBC-NATIVE-BUILD]']
    else:
        commands=[BIN,INSTALL,DUP,WRITE,DENY,FSCK,EXIT]
        repeat='one-shot package fetch already attempted'
        waits=base_waits|{INSTALL:[CHECKED,REQUEST,BAD_FETCH],DUP:[repeat]}
        required += [BINARY_REFUSE,CHECKED,REQUEST,BAD_FETCH,repeat]
        forbidden += [FETCH,EXTRACT,BUILT,SELECTED,'[PBC-GEN] new empty control','[PBC-NATIVE-BUILD]']
        if mode=='corrupt':required += ['[PBC-FETCH] response identity, size or digest refused']
    if mode in ('good','cold'):
        commands=DISCOVERY_COMMANDS+commands
        waits=DISCOVERY_WAITS|waits
        required+=DISCOVERY_MARKERS
    data={'run':{'ready_marker':READY,'cmd':commands,'command_actions':{c:[{'wait_marker':m,'timeout':660 if c==INSTALL else 60} for m in waits[c]] for c in commands}},'required':required,'forbidden':forbidden}
    if mode in ('good','corrupt'):data['run']['net_pbc_https']={'fixture':str(fixture),'mode':'source' if mode=='good' else 'source-corrupt'}
    markers=lane/'markers.json';markers.write_text(json.dumps(data,indent=2)+'\n')
    args=[sys.executable,str(ROOT/'tools/qemu_test.py'),'--disk',str(disk),'--disk-bus','nvme','--uefi','--accel',accel,'--cpus','2','--mem','2G','--qmp-transport','stdio','--timeout','1200','--boot-timeout','180','--cmd-timeout','1000','--markers-file',str(markers),'--workdir',str(lane),'--json']
    if mode not in ('good','corrupt'):args+=['--qemu-arg=-nic','--qemu-arg=none']
    with (lane/'result.json').open('w') as result,(lane/'stderr.log').open('w') as err:subprocess.run(args,cwd=ROOT,stdout=result,stderr=err,check=True)
    d=json.loads((lane/'result.json').read_text());assert d['ok']
    serial=(lane/'qemu-serial.full.log').read_text(errors='replace')
    if mode in ('good','cold'):verify_discovery(serial)
    if mode not in ('cold','context-corrupt'):assert serial.count(REQUEST)==1 and serial.index(BINARY_REFUSE)<serial.index(CHECKED)<serial.index(REQUEST)
    if mode=='good':assert serial.index(FETCH)<serial.index(EXTRACT)<serial.index(BUILT)<serial.index(SELECTED)
    if mode in ('good','corrupt'):
        peer=json.loads((lane/'net-peer.json').read_text());assert peer['ok'] and peer['http_response_bytes']>SOURCE_SIZE
    print('[PBC-INSTALLED-SOURCE] verified actual',mode,flush=True)

def check_good(disk,raw):
    found,data,generation=read_pbc_hashes(disk)
    expected={f'{CTRL}/commit-000001':HEAD,'var/pbc/pbc-stage-bzip2/review.json':PIN}
    for package in json.loads(raw)['packages']:
        for f in package['files']:expected['var/pbc/pbc-stage-bzip2/packages/'+package['name']+'/'+f['path']]=f['sha256']
    assert found==expected
    return {'files':found,'data_sha256':data,'generation':generation}

if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__)
    for arg in ('stock','capsule','review','restore','builder','compact-builder','archive'):p.add_argument('--'+arg,type=Path,required=True)
    p.add_argument('--workdir',type=Path,default=ROOT/'build/pbc-installed-source');p.add_argument('--accel',choices=('tcg','kvm'),default='tcg');p.add_argument('--lanes',nargs='+',choices=('good','corrupt','no-link','context-corrupt'),default=['good','corrupt','no-link','context-corrupt'])
    a=p.parse_args();a.workdir.mkdir(parents=True,exist_ok=True);work=Path(tempfile.mkdtemp(prefix='pbc-installed-source-',dir=a.workdir.resolve()))
    fixture=work/'fixture';generate_source(a.archive,fixture)
    fresh,fences,raw=build_disk(work/'seed',a.stock,a.capsule,a.review,a.restore,a.builder,a.compact_builder,fixture)
    for mode in a.lanes:
        disk=work/(mode+'.img')
        expected_fences=fences
        if mode=='context-corrupt':
            tampered,expected_fences,_=build_disk(work/'tampered-seed',a.stock,a.capsule,a.review,a.restore,a.builder,a.compact_builder,fixture,tamper_context=True)
            shutil.copyfile(tampered,disk)
        else:shutil.copyfile(fresh,disk)
        run(work,disk,mode,fixture,a.accel);assert disk_fences(disk)==expected_fences
        if mode=='good':
            before=check_good(disk,raw);(work/'good'/'receipt.json').write_text(json.dumps(before,indent=2,sort_keys=True)+'\n')
            run(work,disk,'cold',fixture,a.accel);assert disk_fences(disk)==fences
            after=check_good(disk,raw);assert after==before
            (work/'cold'/'receipt.json').write_text(json.dumps(after,indent=2,sort_keys=True)+'\n')
        else:
            assert read_pbc_hashes(disk)[0]=={}
            assert not any(path.startswith('var/pbc/') for path in data_paths(disk))
