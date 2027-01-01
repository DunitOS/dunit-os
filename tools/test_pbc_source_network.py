#!/usr/bin/env python3
"""Actual isolated HTTPS source builds, post-fetch tamper, optional configured proxy."""
import argparse
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
from pbc_network_fixture import generate_source,generate_public_source_proxy,SOURCE_SIZE
from pack_pbc_source_network import build,ROOT

GOOD='[PBC-LIVE-NET-SOURCE] verified network source, real native build and compression roundtrip PASS'
TAMPER='[PBC-LIVE-NET-SOURCE] post-fetch source tamper rejected before extraction/build PASS'
FETCH='[PBC-FETCH] HTTPS verified 810029 bytes'
EXTRACT='[PBC-SOURCE] independently pinned network source tar, exact 56 records and 11 reviewed members extracted'
PINNED='[PBC-SOURCE] exact reviewed source, 2252 SDK entries and native tools verified'
BUILT='[PBC-LIVE] native source-built bzip2, 4 files, 274258 bytes'
COMMON=['[BOOT] firmware=UEFI','[DUNIT-ROOT] live-volatile persist=volatile; no disk mount','[GUI] launching /app/init','[NETD] DHCP bound 192.0.2.12','[PBC-FETCH] outbound capability only','[PBC-LIVE-NET] ordinary witness system-control denied',FETCH]
FATAL=['[PANIC]','[USER-FAULT]','[PBC-FETCH] refused','[PBC-LIVE] binary installed','[DUNITFS] auto-mounted','[BOOT-GPT] candidate']

def sha(path):
    with path.open('rb') as f:return hashlib.file_digest(f,'sha256').hexdigest()

def run(work,iso,fixture,mode,accel,source_disk=None,desktop=False,sealed=False):
    run=work/mode;run.mkdir();wire_mode='source-public' if mode=='public' else 'source';scratch=None
    spec={'fixture':str(fixture),'mode':wire_mode};required=COMMON.copy();forbidden=FATAL.copy()
    if source_disk is not None:
        if source_disk.is_symlink() or not source_disk.is_file() or source_disk.stat().st_size>1024*1024*1024:raise ValueError('only bounded disposable disk fixture')
        scratch=run/'scratch.img';shutil.copyfile(source_disk,scratch);before=sha(scratch);spec['scratch']=str(scratch)
    if mode=='tamper':
        ready=TAMPER;required += ['[PBC-LIVE] refused: source context pin mismatch',TAMPER]
        forbidden += [EXTRACT,PINNED,BUILT,'[PBC-NATIVE-BUILD]']
    else:
        ready=GOOD;required += [EXTRACT,PINNED,'native archive seven exact members PASS','native bzip2 static link PASS','native compiled stream/library witness PASS',BUILT,'Version 1.0.8',GOOD]
        forbidden += ['[PBC-LIVE] refused']
    if sealed:
        required+=['[PBC-LIVE-NET-SOURCE] ordinary compiler/SDK mutation denied']
        if mode!='tamper':required+=['[PBC-SOURCE] sealed compiler and SDK context verified']
    data={'run':{'net_pbc_https':spec,'ready_marker':ready},'required':required,'forbidden':forbidden}
    if desktop:
        data['run']['actions']=[{'wait_marker':'gui_server: desktop ready','timeout':60}];required += ['gui_server: desktop ready']
    mark=run/'markers.json';mark.write_text(json.dumps(data,indent=2)+'\n')
    args=[sys.executable,str(ROOT/'tools/qemu_test.py'),'--iso',str(iso),'--uefi','--accel',accel,'--cpus','2','--mem','2048M','--qmp-transport','stdio','--timeout','720','--boot-timeout','600','--cmd-timeout','40','--markers-file',str(mark),'--workdir',str(run),'--json']
    if scratch is not None:args+=['--block-stats-file',str(run/'blockstats.json')]
    if desktop:args+=['--screenshot',str(run/'desktop.ppm')]
    with (run/'result.json').open('w') as result,(run/'stderr.log').open('w') as err:subprocess.run(args,cwd=ROOT,stdout=result,stderr=err,check=True)
    wire=json.loads((run/'net-peer.json').read_text());assert wire['ok'] and wire['mode']==wire_mode and wire['acd_probes']==3 and wire['acd_announcements']==2
    if mode=='public':
        assert wire['external_host']=='sourceware.org' and wire['encrypted_server_bytes']>SOURCE_SIZE
    else:assert wire['http_response_bytes']>SOURCE_SIZE
    if scratch is not None:
        assert sha(scratch)==before
        stats=json.loads((run/'blockstats.json').read_text());a,b=([r['stats'] for r in stats[phase] if r.get('device')=='nvm'][0] for phase in ('before_commands','after_commands'))
        assert (a['wr_operations'],a['wr_bytes'])==(b['wr_operations'],b['wr_bytes'])
    print('[PBC-SOURCE-NET] verified test lane',mode)

if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__)
    for arg in ('stock','capsule','review','restore','builder','archive','kernel'):p.add_argument('--'+arg,type=Path,required=True)
    p.add_argument('--source-disk',type=Path);p.add_argument('--desktop-archive',type=Path);p.add_argument('--sealed-builder',type=Path)
    p.add_argument('--workdir',type=Path,default=ROOT/'build/pbc-source-network');p.add_argument('--accel',choices=('tcg','kvm'),default='tcg');p.add_argument('--lanes',nargs='+',choices=('local','tamper','public'),default=['local','tamper']);a=p.parse_args()
    a.workdir.mkdir(parents=True,exist_ok=True);work=Path(tempfile.mkdtemp(prefix='pbc-source-network-',dir=a.workdir.resolve()))
    local=work/'fixture';public=work/'proxy-fixture'
    if any(v in a.lanes for v in ('local','tamper')):generate_source(a.archive,local)
    if 'public' in a.lanes:generate_public_source_proxy(public)
    for mode in a.lanes:
        proxy=mode=='public';fixture=public if proxy else local;iso=work/(mode+'.iso')
        desktop=a.desktop_archive if mode=='local' else None
        build(a.stock,a.capsule,a.review,a.restore,a.builder,fixture,a.kernel,iso,proxy_fixture=proxy,tamper_fixture=mode=='tamper',desktop_archive=desktop,sealed_builder=a.sealed_builder)
        run(work,iso,fixture,mode,a.accel,a.source_disk if mode=='local' else None,desktop=desktop is not None,sealed=a.sealed_builder is not None)
