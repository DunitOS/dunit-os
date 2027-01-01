#!/usr/bin/env python3
"""Compact actual DWM network fixture with independent, disposable NVMe image."""
import argparse
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
from pack_pbc_network_fixture import build
from pbc_network_fixture import generate
from test_pbc_network import boot_manifest, verify_wire

ROOT=Path(__file__).resolve().parents[1]

def digest(path):
    with path.open('rb') as f:return hashlib.file_digest(f,'sha256').hexdigest()

def test(work,stock,stage,review,desktop,kernel,source_disk,accel):
    if source_disk.is_symlink() or not source_disk.is_file() or source_disk.stat().st_size>1024*1024*1024:
        raise ValueError('only a bounded disposable regular protected disk fixture')
    fixture=work/'fixture';generate(stage,review,fixture)
    iso=work/'volatile-desktop.iso';build(stock,fixture,iso,volatile=True,desktop_archive=desktop,kernel=kernel)
    run=work/'run';run.mkdir();scratch=run/'scratch.img';shutil.copyfile(source_disk,scratch)
    before=digest(scratch)
    data=boot_manifest(fixture,'good');data['run']['net_pbc_https']['scratch']=str(scratch)
    data['run']['actions']=[{'wait_marker':'gui_server: desktop ready','timeout':60}]
    data['required']+=['[DUNIT-ROOT] live-volatile persist=volatile; no disk mount','[NVME] registered nvme0n1','gui_server: desktop ready']
    data['forbidden']+=['[BOOT-GPT] candidate','[INSTALL-PROTECTED]','Persistent filesystem mounted at /persist']
    markers=run/'markers.json';markers.write_text(json.dumps(data,indent=2)+'\n')
    argv=[sys.executable,str(ROOT/'tools/qemu_test.py'),'--iso',str(iso),'--uefi','--accel',accel,'--cpus','2','--mem','1024M','--qmp-transport','stdio','--timeout','220','--boot-timeout','180','--cmd-timeout','45','--markers-file',str(markers),'--workdir',str(run),'--block-stats-file',str(run/'blockstats.json'),'--screenshot',str(run/'desktop.ppm'),'--json']
    with (run/'result.json').open('w') as out,(run/'harness.stderr').open('w') as err:subprocess.run(argv,cwd=ROOT,stdout=out,stderr=err,check=True)
    verify_wire(run,'good')
    assert digest(scratch)==before
    block=json.loads((run/'blockstats.json').read_text())
    def counters(phase):
        row,=[r for r in block[phase] if r.get('device')=='nvm']
        return tuple(row['stats'][key] for key in ('wr_operations','wr_bytes'))
    # Firmware may touch existing bytes before the guest marker. Never claim
    # zero power-on writes from a post-boot counter. Entire disk hash must be
    # exact, and no new writes after the observed boot marker.
    a,b=counters('before_commands'),counters('after_commands');assert a==b
    print('[PBC-VOLATILE] actual compact DWM, network package and unchanged NVMe SHA',before,'QMP writes before/after',a,b)

if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__)
    for arg in ('stock','stage','review','desktop','kernel','source-disk'):p.add_argument('--'+arg,type=Path,required=True)
    p.add_argument('--workdir',type=Path,default=ROOT/'build/pbc-volatile');p.add_argument('--accel',choices=('tcg','kvm'),default='tcg');a=p.parse_args()
    a.workdir.mkdir(parents=True,exist_ok=True);work=Path(tempfile.mkdtemp(prefix='pbc-volatile-',dir=a.workdir.resolve()))
    test(work,a.stock,a.stage,a.review,a.desktop,a.kernel,a.source_disk,a.accel)
