#!/usr/bin/env python3
"""Actual source-only PBC compile/install and cold reboot on disposable NVMe."""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile
from test_preserve_install import markers
from check_image_profile import read_archive
from pack_pbc_live_test import make_iso
ROOT=Path(__file__).resolve().parents[1]
BASE='[DUNIT-ROOT] recovery persist=volatile reason=explicit-recovery'
PROOF='[PBC-SOURCE] exact reviewed source, 2252 SDK entries and native tools verified'
SUCCESS='[PBC-LIVE] native source-built bzip2, 4 files, 274258 bytes; volatile only'
NATIVE='[PBC-NATIVE-BUILD] native compiled stream/library witness PASS'
EXIT0='/app/pbc returned code=0';EXIT1='/app/pbc returned code=1'
FORBIDDEN=['[PBC-NATIVE-BUILD] FAIL','[PBC-LIVE] binary installed','[DUNITFS] auto-mounted','[INSTALL-PROTECTED]']

def sha(path):
    with path.open('rb') as f:return hashlib.file_digest(f,'sha256').hexdigest()

def run(work,iso,disk,name,data,accel):
    mark=work/(name+'-markers.json');mark.write_text(json.dumps(data,indent=2)+'\n')
    target=work/(name+'-run');target.mkdir()
    args=[sys.executable,str(ROOT/'tools/qemu_test.py'),'--iso',str(iso),'--uefi','--accel',accel,'--cpus','2','--mem','2048M','--qmp-transport','stdio','--timeout','720','--boot-timeout','180','--cmd-timeout','420','--markers-file',str(mark),'--workdir',str(target),'--json',
        '--qemu-arg=-drive','--qemu-arg='+f'if=none,id=nvm,file={disk},format=raw','--qemu-arg=-device','--qemu-arg=nvme,id=nvme0,serial=DUNITSOURCE','--qemu-arg=-device','--qemu-arg=nvme-ns,bus=nvme0,drive=nvm,nsid=1,logical_block_size=512,physical_block_size=4096']
    with (work/(name+'-result.json')).open('w') as out,(work/(name+'.stderr')).open('w') as err:subprocess.run(args,cwd=ROOT,stdout=out,stderr=err,check=True)
    assert json.loads((work/(name+'-result.json')).read_text())['ok']

def test(work,iso,accel):
    disk=work/'scratch.img'
    with disk.open('xb') as f:f.truncate(128*1024*1024)
    original=sha(disk)
    before='exec /app/pbc run bzip2 -h';binary='exec /app/pbc -i bzip2 --binary';source='exec /app/pbc -i bzip2';help='exec /app/pbc  run bzip2 -h';dup='exec /app/pbc  -i bzip2'
    echo='echo source-built-native-roundtrip > /tmp/pbc-input';compress='exec /app/pbc run bzip2 --output /tmp/pbc-compressed -- -1 -c /tmp/pbc-input';check='exec /app/pbc run bzip2 -t /tmp/pbc-compressed';decompress='exec /app/pbc run bzip2 --output /tmp/pbc-roundtrip -- -d -c /tmp/pbc-compressed';read='cat /tmp/pbc-roundtrip'
    waits={before:['[PBC-LIVE] refused',EXIT1],binary:['[PBC-LIVE] refused',EXIT1],source:[PROOF,'native archive seven exact members PASS','native bzip2 static link PASS',NATIVE,SUCCESS,EXIT0],help:['Version 1.0.8',EXIT0],dup:['source candidate already exists',EXIT1],compress:[EXIT0],check:[EXIT0],decompress:[EXIT0],read:['source-built-native-roundtrip']}
    data=markers([before,binary,source,help,dup,echo,compress,check,decompress,read],waits,[BASE,PROOF,NATIVE,SUCCESS,'Version 1.0.8','source-built-native-roundtrip'],FORBIDDEN)
    for step in data['run']['command_actions'][source]:step['timeout']=420
    run(work,iso,disk,'first',data,accel);assert sha(disk)==original
    run(work,iso,disk,'cold',markers([before,binary],{before:['[PBC-LIVE] refused',EXIT1],binary:['[PBC-LIVE] refused',EXIT1]},[BASE,'[PBC-LIVE] refused',EXIT1],FORBIDDEN+[SUCCESS]),accel)
    assert sha(disk)==original
    # Construct an explicitly malformed *test-only* capsule from the exact
    # actual ISO, retaining its kernel and altering one source byte.
    raw=work/'fixture-root.bin';kernel=work/'fixture-kernel.elf'
    for member,path in (('/boot/root-archive.bin',raw),('/boot/kernel.elf',kernel)):
        subprocess.run(['xorriso','-osirrox','on','-indev',str(iso),'-extract',member,str(path)],check=True)
    entries=read_archive(raw.read_bytes());key='/bzip2-src/blocksort.c';body=bytearray(entries[key]);body[len(body)//2]^=1;entries[key]=bytes(body)
    bad=work/'source-tampered.iso';make_iso(entries,{},bad,kernel=kernel)
    fail='[PBC-LIVE] refused: payload digest mismatch'
    run(work,bad,disk,'tampered',markers([source,before],{source:[fail,EXIT1],before:['[PBC-LIVE] refused',EXIT1]},[BASE,fail],FORBIDDEN+[PROOF,NATIVE,SUCCESS]),accel)
    assert sha(disk)==original
    print('[PBC-SOURCE] real native source compile, four pinned artifacts, actual roundtrip and cold reset; disk unchanged',original)

if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__);p.add_argument('--iso',type=Path,required=True);p.add_argument('--workdir',type=Path,default=ROOT/'build/pbc-source');p.add_argument('--accel',choices=('tcg','kvm'),default='tcg');a=p.parse_args();a.workdir.mkdir(parents=True,exist_ok=True);test(Path(tempfile.mkdtemp(prefix='pbc-source-',dir=a.workdir.resolve())),a.iso.resolve(strict=True),a.accel)
