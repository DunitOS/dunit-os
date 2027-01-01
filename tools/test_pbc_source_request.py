#!/usr/bin/env python3
"""Actual fixed source fetch on a Live PBC command, without ambient networking."""
import argparse
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
from pack_pbc_source_network import build, ROOT
from pbc_network_fixture import generate_source, SOURCE_SIZE
from test_pbc_source_network import GOOD, FETCH, EXTRACT, PINNED, BUILT, sha

QUIET='[PBC-LIVE-NET-SOURCE] no fetch before install request'
REQUEST='[PBC-SOURCE] requesting sealed HTTPS fetcher'
ADMITTED='[INIT] pbc-fetcher: Live source requested'
SPAWN='[INIT] pbc-fetcher: spawn pid='
RESULT='[INIT] pbc-fetcher: Live result recorded'
REFUSED='[PBC-LIVE-NET-SOURCE] requested source refused without candidate PASS'
FAIL='[PBC-LIVE] refused: requested HTTPS source fetch failed'
CORRUPT='[PBC-FETCH] response identity, size or digest refused'

def run(work,iso,fixture,mode,accel,source_disk=None,desktop=False):
    lane=work/mode;lane.mkdir()
    required=['[BOOT] firmware=UEFI','[DUNIT-ROOT] live-volatile persist=volatile; no disk mount',
              '[GUI] launching /app/init','[PBC-LIVE-NET] ordinary witness system-control denied',
              '[PBC-LIVE-NET-SOURCE] ordinary compiler/SDK mutation denied',
              QUIET,REQUEST,ADMITTED,SPAWN,RESULT]
    forbidden=['[PANIC]','[USER-FAULT]','[PBC-LIVE] binary installed','[DUNITFS] auto-mounted','[BOOT-GPT] candidate']
    if mode=='good':
        ready=GOOD;required += [FETCH,EXTRACT,PINNED,'[PBC-SOURCE] sealed compiler and SDK context verified',
             'native archive seven exact members PASS','native bzip2 static link PASS',
             'native compiled stream/library witness PASS',BUILT,'Version 1.0.8',GOOD]
        forbidden += ['[PBC-LIVE] refused']
    else:
        ready=REFUSED;required += [FAIL,REFUSED]
        if mode=='corrupt':required += [CORRUPT]
        forbidden += [FETCH,EXTRACT,PINNED,BUILT,'[PBC-NATIVE-BUILD]']
    spec={'fixture':str(fixture),'mode':'source' if mode=='good' else 'source-corrupt'}
    scratch=None
    if source_disk is not None:
        if source_disk.is_symlink() or not source_disk.is_file() or source_disk.stat().st_size>1024*1024*1024:
            raise ValueError('only bounded regular disposable disk fixture')
        scratch=lane/'scratch.img';shutil.copyfile(source_disk,scratch);before=sha(scratch);spec['scratch']=str(scratch)
    data={'run':{'ready_marker':ready},'required':required,'forbidden':forbidden}
    if mode!='no-link':data['run']['net_pbc_https']=spec
    if desktop:
        data['run']['actions']=[{'wait_marker':'gui_server: desktop ready','timeout':60}]
        required += ['gui_server: desktop ready']
    markers=lane/'markers.json';markers.write_text(json.dumps(data,indent=2)+'\n')
    args=[sys.executable,str(ROOT/'tools/qemu_test.py'),'--iso',str(iso),'--uefi','--accel',accel,
          '--cpus','2','--mem','2048M','--qmp-transport','stdio','--timeout','720','--boot-timeout','600',
          '--cmd-timeout','40','--markers-file',str(markers),'--workdir',str(lane),'--json']
    if mode=='no-link':args+=['--qemu-arg=-nic','--qemu-arg=none']
    if scratch is not None:args+=['--block-stats-file',str(lane/'blockstats.json')]
    if desktop:args+=['--screenshot',str(lane/'desktop.ppm')]
    with (lane/'result.json').open('w') as result,(lane/'stderr.log').open('w') as err:
        subprocess.run(args,cwd=ROOT,stdout=result,stderr=err,check=True)
    result=json.loads((lane/'result.json').read_text());assert result['ok']
    serial=(lane/'qemu-serial.log').read_text(errors='replace')
    assert serial.count(ADMITTED)==serial.count(SPAWN)==1
    assert serial.index(QUIET)<serial.index(REQUEST)<serial.index(ADMITTED)<serial.index(SPAWN)<serial.index(RESULT)
    if mode=='good':assert serial.index(FETCH)<serial.index(RESULT)<serial.index(EXTRACT)
    if mode!='no-link':
        wire=json.loads((lane/'net-peer.json').read_text())
        assert wire['ok'] and wire['mode']==spec['mode'] and wire['http_response_bytes']>SOURCE_SIZE
    if scratch is not None:
        assert sha(scratch)==before
        stats=json.loads((lane/'blockstats.json').read_text())
        a,b=([r['stats'] for r in stats[phase] if r.get('device')=='nvm'][0] for phase in ('before_commands','after_commands'))
        assert (a['wr_operations'],a['wr_bytes'])==(b['wr_operations'],b['wr_bytes'])
    print('[PBC-SOURCE-REQUEST] actual verified',mode,flush=True)

if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__)
    for arg in ('stock','capsule','review','restore','builder','sealed-builder','archive','kernel'):
        p.add_argument('--'+arg,type=Path,required=True)
    p.add_argument('--source-disk',type=Path);p.add_argument('--desktop-archive',type=Path)
    p.add_argument('--workdir',type=Path,default=ROOT/'build/pbc-source-request')
    p.add_argument('--accel',choices=('tcg','kvm'),default='tcg')
    p.add_argument('--lanes',nargs='+',choices=('good','corrupt','no-link'),default=['good','corrupt','no-link'])
    a=p.parse_args();a.workdir.mkdir(parents=True,exist_ok=True)
    work=Path(tempfile.mkdtemp(prefix='pbc-source-request-',dir=a.workdir.resolve()))
    fixture=work/'fixture';generate_source(a.archive,fixture)
    for mode in a.lanes:
        desktop=a.desktop_archive if mode=='good' else None;iso=work/(mode+'.iso')
        build(a.stock,a.capsule,a.review,a.restore,a.builder,fixture,a.kernel,iso,
              desktop_archive=desktop,sealed_builder=a.sealed_builder,on_request=True,expect_request_failure=mode!='good')
        run(work,iso,fixture,mode,a.accel,a.source_disk if mode=='good' else None,desktop is not None)
